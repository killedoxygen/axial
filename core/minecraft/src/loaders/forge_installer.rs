use super::api::validate_loader_build_record_identity;
use super::compose::LoaderProfileFragment;
use super::source::VerifiedLoaderSource;
use super::types::{
    LoaderArtifactKind, LoaderBuildRecord, LoaderComponentId, LoaderInstallSource,
    LoaderInstallStrategy,
};
use crate::download::{DownloadError, decode_sha1, library_artifact_plans_for};
use crate::known_good_libraries::{
    BoundInstallerLibraryDeclarations, ClassifiedLibraryDownload, ClassifiedLibraryReconstruction,
    PendingInstallerNetworkDeclarations, PendingInstallerReconstructionDeclarations,
    PendingInstallerReconstructionTerminalDeclarations, PendingInstallerTerminalDeclarations,
    SealedExactLibraryDeclarations, SealedInstallerLibrarySources,
    bind_installer_library_declarations,
};
use crate::launch::{Library, LibraryArtifact, LibraryDownload, maven_to_path};
use crate::portable_path::{PortablePathKey, PortableRelativePath};
use crate::rules::default_environment;
use serde::{Deserialize, Deserializer, de};
use sha1::{Digest as _, Sha1};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[cfg(not(test))]
const MAX_INSTALLER_PROFILE_ENTRY_BYTES: u64 = 8 << 20;
#[cfg(test)]
const MAX_INSTALLER_PROFILE_ENTRY_BYTES: u64 = 8192;
#[cfg(not(test))]
const MAX_INSTALLER_EMBEDDED_ENTRY_BYTES: u64 = 128 << 20;
#[cfg(test)]
const MAX_INSTALLER_EMBEDDED_ENTRY_BYTES: u64 = 1024;
#[cfg(not(test))]
const MAX_INSTALLER_ENTRY_COUNT: usize = 65_536;
#[cfg(test)]
const MAX_INSTALLER_ENTRY_COUNT: usize = 64;
#[cfg(not(test))]
const MAX_INSTALLER_EMBEDDED_TOTAL_BYTES: u64 = 128 << 20;
#[cfg(test)]
const MAX_INSTALLER_EMBEDDED_TOTAL_BYTES: u64 = 4096;
#[cfg(not(test))]
const MAX_FORGE_PROCESSORS: usize = 256;
#[cfg(test)]
const MAX_FORGE_PROCESSORS: usize = 8;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_DATA: usize = 256;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_DATA: usize = 16;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_OUTPUTS: usize = 1024;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_OUTPUTS: usize = 16;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_CLASSPATH: usize = 256;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_CLASSPATH: usize = 16;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_ARGS: usize = 256;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_ARGS: usize = 16;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_STRING_BYTES: usize = 4096;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_STRING_BYTES: usize = 256;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_DECLARATION_BYTES: usize = 2 << 20;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_DECLARATION_BYTES: usize = 4096;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES: u64 = 128 << 20;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES: u64 = 1024;
#[cfg(not(test))]
const MAX_FORGE_PROCESSOR_DATA_TOTAL_BYTES: u64 = 512 << 20;
#[cfg(test)]
const MAX_FORGE_PROCESSOR_DATA_TOTAL_BYTES: u64 = 4096;

#[derive(Debug, Error)]
pub enum ForgeInstallerError {
    #[error("open installer zip: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("installer io: {0}")]
    Io(#[from] std::io::Error),
    #[error("installer json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("version.json not found in installer")]
    MissingVersionJson,
    #[error("invalid installer entry path")]
    InvalidEntryPath,
    #[error("installer entry {name} is too large")]
    EntryTooLarge { name: String },
    #[error("installer contains too many entries")]
    TooManyEntries,
    #[error("installer embedded entries exceed the aggregate size limit")]
    EmbeddedEntriesTooLarge,
    #[error("installer contains a duplicate entry: {name}")]
    DuplicateEntry { name: String },
    #[error("installer declares a missing embedded entry: {name}")]
    MissingDeclaredEntry { name: String },
    #[error("installer contains conflicting embedded Maven artifacts")]
    ConflictingEmbeddedArtifact,
    #[error("installer contains conflicting declarations for library {name}")]
    ConflictingLibraryDeclaration { name: String },
    #[error("installer contains portable case-fold path aliases")]
    PortablePathAlias,
    #[error("installer identity does not match the live loader build")]
    IdentityMismatch,
    #[error("Forge installer declares too many processors")]
    TooManyForgeProcessors,
    #[error("Forge installer declares too many processor data entries")]
    TooManyForgeProcessorData,
    #[error("Forge installer declares too many processor outputs")]
    TooManyForgeProcessorOutputs,
    #[error("Forge processor declarations exceed their structural limits")]
    ForgeProcessorDeclarationsTooLarge,
    #[error("Forge processor declaration is invalid")]
    InvalidForgeProcessor,
    #[error("Forge processor data declaration is invalid")]
    InvalidForgeProcessorData,
    #[error("Forge processor installer data entry is missing")]
    MissingForgeProcessorData,
    #[error("Forge processor installer data entry is too large")]
    ForgeProcessorDataEntryTooLarge,
    #[error("Forge processor installer data exceeds the aggregate size limit")]
    ForgeProcessorDataTooLarge,
    #[error("Forge processor output declaration is invalid")]
    InvalidForgeProcessorOutput,
    #[error("Forge processor declarations contain a portable case-fold alias")]
    ForgeProcessorPortableAlias,
    #[error("Forge processor input does not have an authenticated artifact contract")]
    InvalidForgeProcessorArtifactContract,
    #[error("Forge processor terminal output does not match the final library inventory")]
    InvalidForgeProcessorFinalOutput,
    #[error("download failed: {0}")]
    Download(#[from] DownloadError),
}

impl ForgeInstallerError {
    pub(super) fn diagnostic_kind(&self) -> &'static str {
        match self {
            Self::Zip(_) => "zip",
            Self::Io(_) => "io",
            Self::Json(_) => "json",
            Self::MissingVersionJson => "missing_version_json",
            Self::InvalidEntryPath => "invalid_entry_path",
            Self::EntryTooLarge { .. } => "entry_too_large",
            Self::TooManyEntries => "too_many_entries",
            Self::EmbeddedEntriesTooLarge => "embedded_entries_too_large",
            Self::DuplicateEntry { .. } => "duplicate_entry",
            Self::MissingDeclaredEntry { .. } => "missing_declared_entry",
            Self::ConflictingEmbeddedArtifact => "conflicting_embedded_artifact",
            Self::ConflictingLibraryDeclaration { .. } => "conflicting_library_declaration",
            Self::PortablePathAlias => "portable_path_alias",
            Self::IdentityMismatch => "identity_mismatch",
            Self::TooManyForgeProcessors => "too_many_processors",
            Self::TooManyForgeProcessorData => "too_many_processor_data",
            Self::TooManyForgeProcessorOutputs => "too_many_processor_outputs",
            Self::ForgeProcessorDeclarationsTooLarge => "processor_declarations_too_large",
            Self::InvalidForgeProcessor => "invalid_processor",
            Self::InvalidForgeProcessorData => "invalid_processor_data",
            Self::MissingForgeProcessorData => "missing_processor_data",
            Self::ForgeProcessorDataEntryTooLarge => "processor_data_entry_too_large",
            Self::ForgeProcessorDataTooLarge => "processor_data_too_large",
            Self::InvalidForgeProcessorOutput => "invalid_processor_output",
            Self::ForgeProcessorPortableAlias => "processor_portable_alias",
            Self::InvalidForgeProcessorArtifactContract => "invalid_processor_artifact_contract",
            Self::InvalidForgeProcessorFinalOutput => "invalid_processor_final_output",
            Self::Download(_) => "download",
        }
    }
}

#[derive(Debug)]
pub(crate) struct AuthenticatedForgeInstallerPlan {
    source: VerifiedLoaderSource,
    version: LoaderProfileFragment,
    install_profile_json: Option<Vec<u8>>,
    libraries: Vec<Library>,
    embedded_maven_artifacts: Vec<AuthenticatedEmbeddedMavenArtifact>,
    strip_client_meta: bool,
}

pub(crate) struct BoundForgeInstallerPlan {
    authenticated: AuthenticatedForgeInstallerPlan,
    /// None where an installer has nothing to make for a client.
    processors: Option<BoundProcessorPlan>,
}

pub(crate) struct BoundForgeProcessorExecution {
    plan: BoundProcessorPlan,
    continuation: BoundForgeInstallerContinuation,
}

pub(crate) enum BoundForgeInstallExecution {
    Run(Box<BoundForgeProcessorExecution>),
    Continue(Box<BoundForgeInstallerContinuation>),
}

pub(crate) struct BoundForgeInstallerContinuation {
    source: VerifiedInstallerReceiptSource,
    library_declarations: InstallerDeclarationState,
}

enum InstallerDeclarationState {
    Bound(BoundInstallerLibraryDeclarations),
    NetworkPending(PendingInstallerNetworkDeclarations),
    TerminalPending(PendingInstallerTerminalDeclarations),
    ReconstructionPending(PendingInstallerReconstructionDeclarations),
    ReconstructionTerminal(PendingInstallerReconstructionTerminalDeclarations),
}

pub(crate) struct PendingForgeNetworkInstall {
    execution: BoundForgeInstallExecution,
    jobs: Vec<ClassifiedLibraryDownload>,
}

pub(crate) struct PendingForgeInstallExecution {
    execution: BoundForgeInstallExecution,
}

pub(crate) struct PendingForgeReconstructionSources {
    execution: BoundForgeInstallExecution,
    jobs: Vec<ClassifiedLibraryReconstruction>,
    required_execution_inputs: BTreeSet<PortableRelativePath>,
}

pub(crate) struct PendingForgeReconstructionExecution {
    execution: BoundForgeInstallExecution,
}

impl BoundForgeInstallExecution {
    fn advance<T>(
        self,
        step: impl FnOnce(
            BoundForgeInstallerContinuation,
        ) -> Result<(BoundForgeInstallerContinuation, T), ForgeInstallerError>,
    ) -> Result<(Self, T), ForgeInstallerError> {
        Ok(match self {
            Self::Run(execution) => {
                let BoundForgeProcessorExecution { plan, continuation } = *execution;
                let (continuation, result) = step(continuation)?;
                let execution = BoundForgeProcessorExecution { plan, continuation };
                (Self::Run(Box::new(execution)), result)
            }
            Self::Continue(continuation) => {
                let (continuation, result) = step(*continuation)?;
                (Self::Continue(Box::new(continuation)), result)
            }
        })
    }

    pub(crate) fn into_network_install(
        self,
    ) -> Result<PendingForgeNetworkInstall, ForgeInstallerError> {
        let (execution, jobs) =
            self.advance(BoundForgeInstallerContinuation::into_network_install)?;
        Ok(PendingForgeNetworkInstall { execution, jobs })
    }

    pub(crate) fn into_reconstruction_sources(
        self,
    ) -> Result<PendingForgeReconstructionSources, ForgeInstallerError> {
        let (execution, jobs) =
            self.advance(BoundForgeInstallerContinuation::into_reconstruction_sources)?;
        let required_execution_inputs = match &execution {
            Self::Run(execution) => execution
                .plan
                .inputs
                .iter()
                .filter(|(_, source)| matches!(source, BoundProcessorInputSource::Download))
                .map(|(path, _)| path.clone())
                .collect(),
            Self::Continue(_) => BTreeSet::new(),
        };
        Ok(PendingForgeReconstructionSources {
            execution,
            jobs,
            required_execution_inputs,
        })
    }
}

impl PendingForgeNetworkInstall {
    pub(crate) fn into_parts(
        self,
    ) -> (PendingForgeInstallExecution, Vec<ClassifiedLibraryDownload>) {
        (
            PendingForgeInstallExecution {
                execution: self.execution,
            },
            self.jobs,
        )
    }
}

impl PendingForgeInstallExecution {
    pub(crate) fn complete_network(
        self,
        sources: Vec<crate::download::library_source::RetainedLibraryComponentSource>,
    ) -> Result<BoundForgeInstallExecution, ForgeInstallerError> {
        let (execution, ()) = self
            .execution
            .advance(|continuation| Ok((continuation.complete_network(sources)?, ())))?;
        Ok(execution)
    }
}

impl PendingForgeReconstructionSources {
    pub(crate) fn into_parts(
        self,
    ) -> (
        PendingForgeReconstructionExecution,
        Vec<ClassifiedLibraryReconstruction>,
        BTreeSet<PortableRelativePath>,
    ) {
        (
            PendingForgeReconstructionExecution {
                execution: self.execution,
            },
            self.jobs,
            self.required_execution_inputs,
        )
    }
}

impl PendingForgeReconstructionExecution {
    pub(crate) fn complete_sources(
        self,
        streamed: Vec<crate::download::ExactLibraryDownloadProof>,
    ) -> Result<BoundForgeInstallExecution, ForgeInstallerError> {
        let (execution, ()) = self.execution.advance(|continuation| {
            Ok((continuation.complete_reconstruction_sources(streamed)?, ()))
        })?;
        Ok(execution)
    }
}

pub(crate) struct VerifiedInstallerReceiptSource {
    source: VerifiedLoaderSource,
    version: LoaderProfileFragment,
    strip_client_meta: bool,
}

pub(crate) struct AuthenticatedInstallerInput<Libraries> {
    source: VerifiedInstallerReceiptSource,
    libraries: Libraries,
}

pub(crate) type AuthenticatedInstallerReceiptInput =
    AuthenticatedInstallerInput<SealedInstallerLibrarySources>;
pub(crate) type AuthenticatedInstallerReconstructionInput =
    AuthenticatedInstallerInput<SealedExactLibraryDeclarations>;

pub(crate) struct VerifiedInstallerClientBytes {
    bytes: Vec<u8>,
    stripped: bool,
    base_size: u64,
    base_sha1: [u8; 20],
}

pub(crate) struct BoundProcessorPlan {
    pub(super) steps: Vec<BoundProcessorStep>,
    pub(super) data: BTreeMap<String, BoundProcessorData>,
    pub(super) installer_data: BTreeMap<PortableRelativePath, Vec<u8>>,
    pub(super) inputs: BTreeMap<PortableRelativePath, BoundProcessorInputSource>,
    /// All files that the steps make.
    pub(super) generated: BTreeSet<PortableRelativePath>,
    /// The generated files that belong to the installed loader.
    pub(super) runtime: Vec<GeneratedRuntimeFile>,
}

pub(super) enum BoundProcessorStep {
    Java(BoundJavaStep),
    DownloadMojmaps(PortableRelativePath),
}

pub(super) struct BoundJavaStep {
    pub(super) jar: BoundProcessorArtifact,
    pub(super) classpath: Vec<BoundProcessorArtifact>,
    pub(super) args: Vec<BoundProcessorArgument>,
    /// The files whose digest the installer declares.
    pub(super) outputs: BTreeMap<PortableRelativePath, [u8; 20]>,
}

pub(super) struct GeneratedRuntimeFile {
    pub(super) path: PortableRelativePath,
    pub(super) expectation: BoundProcessorOutputExpectation,
    pub(super) expected_size: Option<u64>,
}

pub(super) enum BoundProcessorArgument {
    Artifact(BoundProcessorArtifact),
    Template(Vec<BoundProcessorArgumentPart>),
}

pub(super) enum BoundProcessorArgumentPart {
    Literal(String),
    DataToken(String),
    BuiltinToken(ProcessorBuiltinToken),
}

#[derive(Clone, Copy)]
pub(super) enum ProcessorBuiltinToken {
    MinecraftJar,
    Side,
    MinecraftVersion,
    Root,
    LibraryDir,
    Installer,
}

#[derive(Clone)]
pub(super) struct BoundProcessorArtifact {
    pub(super) coordinate: String,
    pub(super) relative_path: PortableRelativePath,
}

pub(super) enum BoundProcessorData {
    Artifact(BoundProcessorArtifact),
    InstallerData(PortableRelativePath),
    Literal(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BoundProcessorOutputExpectation {
    ProviderSha1([u8; 20]),
    Derived(ProcessorDerivation),
}

#[derive(Clone, Debug)]
pub(crate) struct ProcessorDerivation(Arc<()>);

impl PartialEq for ProcessorDerivation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ProcessorDerivation {}

#[cfg(test)]
impl ProcessorDerivation {
    pub(crate) fn from_test() -> Self {
        Self(Arc::new(()))
    }
}

#[derive(Clone, Copy)]
pub(super) enum BoundProcessorInputSource {
    Download,
    Embedded,
}

pub(super) enum BoundProcessorNetworkInput {
    Retained(crate::download::library_source::RetainedLibrarySourceReplay),
    ReconstructionWorkspace,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AuthenticatedEmbeddedMavenArtifact {
    relative_path: PortableRelativePath,
    bytes: Vec<u8>,
}

pub(crate) struct AuthenticatedInstallerLibraryInputs {
    pub(crate) libraries: Vec<Library>,
    pub(crate) embedded_artifacts: Vec<AuthenticatedEmbeddedMavenArtifact>,
    pub(crate) terminal_outputs: Vec<(
        PortableRelativePath,
        BoundProcessorOutputExpectation,
        Option<u64>,
    )>,
}

#[cfg(test)]
impl AuthenticatedInstallerLibraryInputs {
    pub(crate) fn from_test(
        libraries: Vec<Library>,
        embedded_artifacts: Vec<(PortableRelativePath, Vec<u8>)>,
        terminal_outputs: Vec<(PortableRelativePath, [u8; 20], Option<u64>)>,
    ) -> Self {
        Self::from_test_with_expectations(
            libraries,
            embedded_artifacts,
            terminal_outputs
                .into_iter()
                .map(|(path, sha1, size)| {
                    (
                        path,
                        BoundProcessorOutputExpectation::ProviderSha1(sha1),
                        size,
                    )
                })
                .collect(),
        )
    }

    pub(crate) fn from_test_with_expectations(
        libraries: Vec<Library>,
        embedded_artifacts: Vec<(PortableRelativePath, Vec<u8>)>,
        terminal_outputs: Vec<(
            PortableRelativePath,
            BoundProcessorOutputExpectation,
            Option<u64>,
        )>,
    ) -> Self {
        Self {
            libraries,
            embedded_artifacts: embedded_artifacts
                .into_iter()
                .map(
                    |(relative_path, bytes)| AuthenticatedEmbeddedMavenArtifact {
                        relative_path,
                        bytes,
                    },
                )
                .collect(),
            terminal_outputs,
        }
    }
}

#[cfg(test)]
impl AuthenticatedForgeInstallerPlan {
    pub(crate) fn source_bytes(&self) -> &[u8] {
        self.source.bytes()
    }

    pub(crate) fn libraries(&self) -> &[Library] {
        &self.libraries
    }

    pub(crate) fn embedded_maven_artifacts(&self) -> &[AuthenticatedEmbeddedMavenArtifact] {
        &self.embedded_maven_artifacts
    }

    pub(crate) fn strip_client_meta(&self) -> bool {
        self.strip_client_meta
    }
}

impl BoundForgeInstallerPlan {
    #[cfg(test)]
    pub(crate) fn processors(&self) -> Option<&BoundProcessorPlan> {
        self.processors.as_ref()
    }

    pub(crate) fn into_install_execution(
        self,
    ) -> Result<BoundForgeInstallExecution, ForgeInstallerError> {
        let AuthenticatedForgeInstallerPlan {
            source,
            version,
            install_profile_json: _,
            libraries,
            embedded_maven_artifacts,
            strip_client_meta,
        } = self.authenticated;
        let terminal_outputs = self
            .processors
            .iter()
            .flat_map(|plan| &plan.runtime)
            .map(|file| {
                (
                    file.path.clone(),
                    file.expectation.clone(),
                    file.expected_size,
                )
            })
            .collect();
        let library_declarations = bind_installer_library_declarations(
            AuthenticatedInstallerLibraryInputs {
                libraries,
                embedded_artifacts: embedded_maven_artifacts,
                terminal_outputs,
            },
            default_environment(),
        )
        .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        let continuation = BoundForgeInstallerContinuation {
            source: VerifiedInstallerReceiptSource {
                source,
                version,
                strip_client_meta,
            },
            library_declarations: InstallerDeclarationState::Bound(library_declarations),
        };
        Ok(match self.processors {
            Some(plan) => BoundForgeInstallExecution::Run(Box::new(BoundForgeProcessorExecution {
                plan,
                continuation,
            })),
            None => BoundForgeInstallExecution::Continue(Box::new(continuation)),
        })
    }
}

impl BoundForgeProcessorExecution {
    fn has_exact_terminal_declarations(&self) -> bool {
        !self.plan.runtime.is_empty()
            && self.plan.runtime.iter().all(|file| {
                file.expected_size.is_some()
                    && matches!(
                        file.expectation,
                        BoundProcessorOutputExpectation::ProviderSha1(_)
                    )
            })
    }

    pub(super) fn into_parts(self) -> (BoundForgeInstallerContinuation, BoundProcessorPlan) {
        (self.continuation, self.plan)
    }

    pub(crate) fn into_declared_reconstruction(
        self: Box<Self>,
    ) -> Result<BoundForgeInstallerContinuation, Box<Self>> {
        if !self.has_exact_terminal_declarations() {
            return Err(self);
        }
        Ok(self.continuation)
    }
}

impl BoundForgeInstallerContinuation {
    pub(super) fn source_bytes(&self) -> &[u8] {
        self.source.source_bytes()
    }

    pub(super) fn embedded_maven_artifact(
        &self,
        path: &PortableRelativePath,
    ) -> Option<&AuthenticatedEmbeddedMavenArtifact> {
        match &self.library_declarations {
            InstallerDeclarationState::NetworkPending(declarations) => {
                declarations.embedded_maven_artifact(path)
            }
            InstallerDeclarationState::TerminalPending(declarations) => {
                declarations.embedded_maven_artifact(path)
            }
            InstallerDeclarationState::ReconstructionPending(declarations) => {
                declarations.embedded_maven_artifact(path)
            }
            InstallerDeclarationState::ReconstructionTerminal(declarations) => {
                declarations.embedded_maven_artifact(path)
            }
            InstallerDeclarationState::Bound(_) => None,
        }
    }

    pub(super) fn network_input_source(
        &self,
        path: &PortableRelativePath,
    ) -> Result<BoundProcessorNetworkInput, crate::loaders::types::LoaderError> {
        match &self.library_declarations {
            InstallerDeclarationState::TerminalPending(declarations) => declarations
                .replay_network_source(path)?
                .map(BoundProcessorNetworkInput::Retained)
                .ok_or_else(|| {
                    crate::loaders::types::LoaderError::Verify(
                        "retained processor network source is missing".to_string(),
                    )
                }),
            InstallerDeclarationState::ReconstructionTerminal(_) => {
                Ok(BoundProcessorNetworkInput::ReconstructionWorkspace)
            }
            InstallerDeclarationState::Bound(_)
            | InstallerDeclarationState::NetworkPending(_)
            | InstallerDeclarationState::ReconstructionPending(_) => {
                Err(crate::loaders::types::LoaderError::Verify(
                    "processor network source authority is incomplete".to_string(),
                ))
            }
        }
    }

    pub(super) fn matches_execution_identity(
        &self,
        target_version_id: &str,
        minecraft_version: &str,
    ) -> bool {
        self.source.version.inherits_from == minecraft_version
            && self
                .source
                .source
                .matches_logical_identity(target_version_id)
    }

    pub(crate) fn into_receipt_input(
        self,
    ) -> Result<AuthenticatedInstallerReceiptInput, ForgeInstallerError> {
        self.into_receipt_input_inner(None)
    }

    pub(crate) fn into_observed_receipt_input(
        self,
        outputs: crate::loaders::VerifiedProcessorOutputs,
    ) -> Result<AuthenticatedInstallerReceiptInput, ForgeInstallerError> {
        self.into_receipt_input_inner(Some(outputs))
    }

    fn into_receipt_input_inner(
        self,
        outputs: Option<crate::loaders::VerifiedProcessorOutputs>,
    ) -> Result<AuthenticatedInstallerReceiptInput, ForgeInstallerError> {
        let InstallerDeclarationState::TerminalPending(declarations) = self.library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let sealed = match outputs {
            Some(outputs) => declarations.seal_terminal_outputs(outputs),
            None => declarations.seal_without_terminal_outputs(),
        };
        Ok(AuthenticatedInstallerInput {
            source: self.source,
            libraries: sealed.map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?,
        })
    }

    pub(crate) fn into_reconstruction_receipt_input(
        self,
    ) -> Result<AuthenticatedInstallerReconstructionInput, ForgeInstallerError> {
        self.into_reconstruction_receipt_input_inner(None)
    }

    pub(crate) fn into_observed_reconstruction_receipt_input(
        self,
        outputs: crate::loaders::VerifiedProcessorOutputs,
    ) -> Result<AuthenticatedInstallerReconstructionInput, ForgeInstallerError> {
        self.into_reconstruction_receipt_input_inner(Some(outputs))
    }

    fn into_reconstruction_receipt_input_inner(
        self,
        outputs: Option<crate::loaders::VerifiedProcessorOutputs>,
    ) -> Result<AuthenticatedInstallerReconstructionInput, ForgeInstallerError> {
        let InstallerDeclarationState::ReconstructionTerminal(declarations) =
            self.library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let sealed = match outputs {
            Some(outputs) => declarations.seal_observed_terminal_outputs(outputs),
            None => declarations.seal_declared_terminal_outputs(),
        };
        Ok(AuthenticatedInstallerInput {
            source: self.source,
            libraries: sealed.map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?,
        })
    }

    fn into_network_install(
        self,
    ) -> Result<(Self, Vec<ClassifiedLibraryDownload>), ForgeInstallerError> {
        let InstallerDeclarationState::Bound(declarations) = self.library_declarations else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let (declarations, jobs) = declarations
            .into_network_jobs()
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok((
            Self {
                source: self.source,
                library_declarations: InstallerDeclarationState::NetworkPending(declarations),
            },
            jobs,
        ))
    }

    fn into_reconstruction_sources(
        self,
    ) -> Result<(Self, Vec<ClassifiedLibraryReconstruction>), ForgeInstallerError> {
        let InstallerDeclarationState::Bound(declarations) = self.library_declarations else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let (declarations, jobs) = declarations.into_reconstruction_jobs();
        Ok((
            Self {
                source: self.source,
                library_declarations: InstallerDeclarationState::ReconstructionPending(
                    declarations,
                ),
            },
            jobs,
        ))
    }

    fn complete_network(
        self,
        sources: Vec<crate::download::library_source::RetainedLibraryComponentSource>,
    ) -> Result<Self, ForgeInstallerError> {
        let InstallerDeclarationState::NetworkPending(declarations) = self.library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let declarations = declarations
            .complete_network(sources)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok(Self {
            source: self.source,
            library_declarations: InstallerDeclarationState::TerminalPending(declarations),
        })
    }

    fn complete_reconstruction_sources(
        self,
        streamed: Vec<crate::download::ExactLibraryDownloadProof>,
    ) -> Result<Self, ForgeInstallerError> {
        let InstallerDeclarationState::ReconstructionPending(declarations) =
            self.library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let declarations = declarations
            .complete_network(streamed)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok(Self {
            source: self.source,
            library_declarations: InstallerDeclarationState::ReconstructionTerminal(declarations),
        })
    }
}

impl<Libraries> AuthenticatedInstallerInput<Libraries> {
    pub(crate) fn version(&self) -> &LoaderProfileFragment {
        self.source.version()
    }

    pub(crate) fn derive_child_client_bytes(
        &self,
        authenticated_base_bytes: &[u8],
    ) -> Result<VerifiedInstallerClientBytes, ForgeInstallerError> {
        self.source
            .derive_child_client_bytes(authenticated_base_bytes)
    }

    pub(crate) fn into_parts(self) -> (VerifiedInstallerReceiptSource, Libraries) {
        (self.source, self.libraries)
    }
}

impl VerifiedInstallerReceiptSource {
    pub(crate) fn source_bytes(&self) -> &[u8] {
        self.source.bytes()
    }

    pub(crate) fn version(&self) -> &LoaderProfileFragment {
        &self.version
    }

    pub(crate) fn matches_record(&self, record: &LoaderBuildRecord) -> bool {
        matches!(
            &record.install_source,
            LoaderInstallSource::InstallerJar { url }
                if self.source.matches_contract(url, &record.version_id)
        )
    }

    pub(crate) fn derive_child_client_bytes(
        &self,
        authenticated_base_bytes: &[u8],
    ) -> Result<VerifiedInstallerClientBytes, ForgeInstallerError> {
        let bytes = if self.strip_client_meta {
            strip_signed_metadata_in_memory(authenticated_base_bytes, "Minecraft client")?
        } else {
            authenticated_base_bytes.to_vec()
        };
        Ok(VerifiedInstallerClientBytes {
            bytes,
            stripped: self.strip_client_meta,
            base_size: authenticated_base_bytes.len() as u64,
            base_sha1: Sha1::digest(authenticated_base_bytes).into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn from_test(version_libraries: Vec<Library>, strip_client_meta: bool) -> Self {
        let version = LoaderProfileFragment {
            main_class: "example.LoaderMain".to_string(),
            libraries: version_libraries,
            ..LoaderProfileFragment::default()
        };
        Self {
            source: VerifiedLoaderSource::from_test_bytes(b"verified installer".to_vec()),
            version,
            strip_client_meta,
        }
    }
}

impl VerifiedInstallerClientBytes {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub(crate) fn matches_derivation(
        &self,
        source: &VerifiedInstallerReceiptSource,
        authenticated_base_bytes: &[u8],
    ) -> bool {
        let actual_base_sha1: [u8; 20] = Sha1::digest(authenticated_base_bytes).into();
        self.base_size == authenticated_base_bytes.len() as u64
            && self.base_sha1 == actual_base_sha1
            && self.stripped == source.strip_client_meta
    }
}

impl AuthenticatedEmbeddedMavenArtifact {
    pub(crate) fn relative_path(&self) -> &PortableRelativePath {
        &self.relative_path
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn into_parts(self) -> (PortableRelativePath, Vec<u8>) {
        (self.relative_path, self.bytes)
    }
}

#[derive(Debug, Deserialize)]
struct LegacyInstallProfile {
    install: LegacyInstallData,
    #[serde(default)]
    minecraft: String,
    #[serde(rename = "versionInfo")]
    version_info: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct LegacyInstallData {
    path: String,
    #[serde(rename = "filePath")]
    file_path: String,
    target: String,
    #[serde(default)]
    minecraft: String,
    #[serde(default, rename = "stripMeta")]
    strip_meta: bool,
}

#[derive(Debug, Deserialize)]
struct InstallProfileDeclarations {
    #[serde(default)]
    spec: Option<i32>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    minecraft: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    processors: Vec<ProcessorDeclaration>,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    data: BTreeMap<String, ProcessorDataDeclaration>,
}

#[derive(Debug, Deserialize)]
struct ProcessorDeclaration {
    #[serde(default)]
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    sides: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_unique_map")]
    outputs: BTreeMap<String, String>,
}

impl ProcessorDeclaration {
    fn runs_for_client(&self) -> bool {
        self.sides.is_empty() || self.sides.iter().any(|side| side == "client")
    }
}

#[derive(Debug, Deserialize)]
struct ProcessorDataDeclaration {
    #[serde(default)]
    client: String,
}

fn deserialize_unique_map<'de, D, V>(deserializer: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct UniqueMapVisitor<V>(PhantomData<V>);

    impl<'de, V> de::Visitor<'de> for UniqueMapVisitor<V>
    where
        V: Deserialize<'de>,
    {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique keys")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: de::MapAccess<'de>,
        {
            let mut values = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, V>()? {
                if values.insert(key, value).is_some() {
                    return Err(de::Error::custom("duplicate map key"));
                }
            }
            Ok(values)
        }
    }

    deserializer.deserialize_map(UniqueMapVisitor(PhantomData))
}

pub(crate) fn plan_authenticated_installer(
    source: VerifiedLoaderSource,
) -> Result<AuthenticatedForgeInstallerPlan, ForgeInstallerError> {
    let mut archive = ZipArchive::new(std::io::Cursor::new(source.bytes()))?;
    if archive.len() > MAX_INSTALLER_ENTRY_COUNT {
        return Err(ForgeInstallerError::TooManyEntries);
    }

    let mut authored_version_json = None;
    let mut install_profile_json = None;
    let mut embedded_candidates = Vec::new();
    let mut embedded_casefold = HashMap::new();
    let mut source_entry_counts = HashMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.to_string();
        *source_entry_counts.entry(name.clone()).or_insert(0_usize) += 1;
        match name.as_str() {
            "version.json" => {
                if authored_version_json.is_some() {
                    return Err(ForgeInstallerError::DuplicateEntry { name });
                }
                authored_version_json = Some(read_bounded_entry(
                    &mut entry,
                    "version.json",
                    MAX_INSTALLER_PROFILE_ENTRY_BYTES,
                )?);
            }
            "install_profile.json" => {
                if install_profile_json.is_some() {
                    return Err(ForgeInstallerError::DuplicateEntry { name });
                }
                install_profile_json = Some(read_bounded_entry(
                    &mut entry,
                    "install_profile.json",
                    MAX_INSTALLER_PROFILE_ENTRY_BYTES,
                )?);
            }
            _ => {
                let Some(relative) = name.strip_prefix("maven/") else {
                    continue;
                };
                if relative.is_empty() || entry.is_dir() || relative.ends_with('/') {
                    continue;
                }
                let path = PortableRelativePath::new_exact(relative)
                    .map_err(|_| ForgeInstallerError::InvalidEntryPath)?;
                match insert_portable_path(&mut embedded_casefold, &path)? {
                    true => {}
                    false => return Err(ForgeInstallerError::DuplicateEntry { name }),
                }
                embedded_candidates.push((index, path, relative.to_string()));
            }
        }
    }

    let effective_version_json = match (
        authored_version_json.as_ref(),
        install_profile_json.as_deref(),
    ) {
        (Some(version_json), _) => version_json.clone(),
        (None, Some(profile)) => extract_legacy_version_info(profile)?,
        (None, None) => return Err(ForgeInstallerError::MissingVersionJson),
    };
    let mut version_fragment =
        serde_json::from_slice::<LoaderProfileFragment>(&effective_version_json)?;
    crate::launch::replace_libraries(
        &mut version_fragment.libraries,
        version_fragment.arguments.as_mut(),
        &mut version_fragment.minecraft_arguments,
        &default_environment(),
    );
    let install_info = install_profile_json
        .as_deref()
        .map(serde_json::from_slice::<InstallProfileDeclarations>)
        .transpose()?;
    let libraries = merge_libraries_by_name(
        &version_fragment.libraries,
        install_info
            .as_ref()
            .map(|info| info.libraries.as_slice())
            .unwrap_or(&[]),
    )?;
    let legacy_profile = install_profile_json
        .as_deref()
        .and_then(|profile| serde_json::from_slice::<LegacyInstallProfile>(profile).ok());
    let legacy_path = legacy_profile
        .as_ref()
        .map(legacy_root_artifact_path)
        .transpose()?;

    let mut embedded = BTreeMap::new();
    let mut embedded_total = 0_u64;
    for (index, path, source_name) in embedded_candidates {
        let mut entry = archive.by_index(index)?;
        let bytes = read_embedded_entry(&mut entry, &source_name, &mut embedded_total)?;
        embedded.insert(path, bytes);
    }
    if let (Some(profile), Some(path)) = (legacy_profile.as_ref(), legacy_path) {
        add_legacy_root_artifact(
            &mut archive,
            profile,
            path,
            &source_entry_counts,
            &mut embedded_casefold,
            &mut embedded,
            &mut embedded_total,
        )?;
    }
    drop(archive);

    Ok(AuthenticatedForgeInstallerPlan {
        source,
        version: version_fragment,
        install_profile_json,
        libraries,
        embedded_maven_artifacts: embedded
            .into_iter()
            .map(
                |(relative_path, bytes)| AuthenticatedEmbeddedMavenArtifact {
                    relative_path,
                    bytes,
                },
            )
            .collect(),
        strip_client_meta: legacy_profile.is_some_and(|profile| profile.install.strip_meta),
    })
}

pub(crate) fn bind_authenticated_installer_plan(
    mut authenticated: AuthenticatedForgeInstallerPlan,
    record: &LoaderBuildRecord,
) -> Result<BoundForgeInstallerPlan, ForgeInstallerError> {
    if validate_loader_build_record_identity(record).is_err()
        || record.component_name != record.component_id.display_name()
        || record.artifact_kind != LoaderArtifactKind::InstallerJar
        || !matches!(
            &record.install_source,
            LoaderInstallSource::InstallerJar { url } if !url.is_empty()
        )
    {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    let install_profile = authenticated
        .install_profile_json
        .as_deref()
        .map(serde_json::from_slice::<InstallProfileDeclarations>)
        .transpose()?;
    let legacy_profile = authenticated
        .install_profile_json
        .as_deref()
        .and_then(|profile| serde_json::from_slice::<LegacyInstallProfile>(profile).ok());
    if legacy_profile.is_some()
        && install_profile
            .as_ref()
            .is_some_and(|profile| !profile.processors.is_empty() || !profile.data.is_empty())
    {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }

    let root_artifact = match (record.component_id, record.strategy) {
        (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern) => {
            if legacy_profile.is_some() {
                return Err(ForgeInstallerError::IdentityMismatch);
            }
            validate_effective_version_identity(
                &mut authenticated.version,
                record,
                EffectiveProfileShape::Modern,
            )?;
            let (spec, classifier, root_artifact) =
                match install_profile.as_ref().and_then(|profile| profile.spec) {
                    Some(0) => (0, "", RootArtifact::Plain),
                    Some(1) => (1, ":shim", RootArtifact::Universal),
                    _ => return Err(ForgeInstallerError::IdentityMismatch),
                };
            let expected_path = format!(
                "net.minecraftforge:forge:{}-{}{classifier}",
                record.minecraft_version, record.loader_version
            );
            validate_modern_install_profile(
                install_profile.as_ref(),
                record,
                spec,
                Some(&expected_path),
            )?;
            root_artifact
        }
        (LoaderComponentId::NeoForge, LoaderInstallStrategy::NeoForgeModern) => {
            if legacy_profile.is_some() {
                return Err(ForgeInstallerError::IdentityMismatch);
            }
            validate_effective_version_identity(
                &mut authenticated.version,
                record,
                EffectiveProfileShape::Modern,
            )?;
            validate_modern_install_profile(install_profile.as_ref(), record, 1, None)?;
            RootArtifact::Universal
        }
        (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeLegacyInstaller) => {
            if let Some(legacy_profile) = legacy_profile.as_ref() {
                validate_effective_version_identity(
                    &mut authenticated.version,
                    record,
                    EffectiveProfileShape::LegacyVersionInfo,
                )?;
                validate_legacy_install_profile(legacy_profile, record, &authenticated.version)?;
                RootArtifact::Universal
            } else {
                validate_effective_version_identity(
                    &mut authenticated.version,
                    record,
                    EffectiveProfileShape::Modern,
                )?;
                let expected_path = format!(
                    "net.minecraftforge:forge:{}-{}",
                    record.minecraft_version, record.loader_version
                );
                validate_modern_install_profile(
                    install_profile.as_ref(),
                    record,
                    0,
                    Some(&expected_path),
                )?;
                RootArtifact::Plain
            }
        }
        _ => return Err(ForgeInstallerError::IdentityMismatch),
    };
    validate_component_root_libraries(&authenticated.libraries, record, root_artifact)?;
    let mut processors = None;
    if legacy_profile.is_none() {
        let profile = install_profile
            .as_ref()
            .ok_or(ForgeInstallerError::IdentityMismatch)?;
        validate_processor_bounds(profile)?;
        if profile
            .processors
            .iter()
            .any(ProcessorDeclaration::runs_for_client)
        {
            processors = Some(bind_forge_processor_plan(
                authenticated.source.bytes(),
                &record.minecraft_version,
                profile,
                &mut authenticated.libraries,
                &authenticated.embedded_maven_artifacts,
            )?);
        }
    }

    Ok(BoundForgeInstallerPlan {
        authenticated,
        processors,
    })
}

/// The values that an installer gives its client steps, read when a step names them.
struct ClientData<'a> {
    declared: &'a BTreeMap<String, ProcessorDataDeclaration>,
    values: BTreeMap<String, BoundProcessorData>,
}

impl ClientData<'_> {
    fn get(&mut self, token: &str) -> Result<&BoundProcessorData, ForgeInstallerError> {
        if !self.values.contains_key(token) {
            let declared = self
                .declared
                .get(token)
                .ok_or(ForgeInstallerError::InvalidForgeProcessorData)?;
            self.values
                .insert(token.to_string(), parse_processor_data(&declared.client)?);
        }
        Ok(&self.values[token])
    }
}

/// A file that the client steps make.
struct GeneratedFile {
    coordinate: String,
    sha1: Option<[u8; 20]>,
    steps: BTreeSet<usize>,
}

/// The files that the client steps name. What an installer brings along or downloads is an input, and the steps
/// themselves make the rest.
struct ClientFiles {
    listed: BTreeMap<PortableRelativePath, (Option<[u8; 20]>, Option<u64>)>,
    sources: BTreeMap<PortableRelativePath, BoundProcessorInputSource>,
    inputs: BTreeMap<PortableRelativePath, BoundProcessorInputSource>,
    generated: BTreeMap<PortableRelativePath, GeneratedFile>,
    spellings: HashMap<PortablePathKey, String>,
}

impl ClientFiles {
    fn of(
        libraries: &[Library],
        embedded: &[AuthenticatedEmbeddedMavenArtifact],
    ) -> Result<Self, ForgeInstallerError> {
        let invalid = || ForgeInstallerError::InvalidForgeProcessorArtifactContract;
        let mut files = Self {
            listed: BTreeMap::new(),
            sources: BTreeMap::new(),
            inputs: BTreeMap::new(),
            generated: BTreeMap::new(),
            spellings: HashMap::new(),
        };
        let plans =
            library_artifact_plans_for(libraries, &default_environment()).map_err(|_| invalid())?;
        for plan in plans {
            insert_portable_path(&mut files.spellings, &plan.relative_path)?;
            let sha1 = match plan.expected.sha1.as_deref() {
                Some(value) => Some(decode_sha1(value).ok_or_else(invalid)?),
                None => None,
            };
            if plan.source_url.is_some() {
                files.sources.insert(
                    plan.relative_path.clone(),
                    BoundProcessorInputSource::Download,
                );
            }
            files
                .listed
                .insert(plan.relative_path, (sha1, plan.expected.size));
        }
        for artifact in embedded {
            insert_portable_path(&mut files.spellings, artifact.relative_path())?;
            files.sources.insert(
                artifact.relative_path().clone(),
                BoundProcessorInputSource::Embedded,
            );
        }
        for (path, (sha1, _)) in &files.listed {
            if !files.sources.contains_key(path) {
                files.generated.insert(
                    path.clone(),
                    GeneratedFile {
                        coordinate: String::new(),
                        sha1: *sha1,
                        steps: BTreeSet::new(),
                    },
                );
            }
        }
        Ok(files)
    }

    fn input(&mut self, artifact: &BoundProcessorArtifact) -> Result<(), ForgeInstallerError> {
        insert_portable_path(&mut self.spellings, &artifact.relative_path)?;
        let source = self
            .sources
            .get(&artifact.relative_path)
            .ok_or(ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        self.inputs.insert(artifact.relative_path.clone(), *source);
        Ok(())
    }

    fn output(
        &mut self,
        artifact: &BoundProcessorArtifact,
        step: usize,
    ) -> Result<&mut GeneratedFile, ForgeInstallerError> {
        insert_portable_path(&mut self.spellings, &artifact.relative_path)?;
        let listed = self.listed.get(&artifact.relative_path);
        let file = self
            .generated
            .entry(artifact.relative_path.clone())
            .or_insert_with(|| GeneratedFile {
                coordinate: artifact.coordinate.clone(),
                sha1: listed.and_then(|(sha1, _)| *sha1),
                steps: BTreeSet::new(),
            });
        file.steps.insert(step);
        Ok(file)
    }

    /// An argument can name a file to read or to make.
    fn argument(
        &mut self,
        artifact: &BoundProcessorArtifact,
        step: usize,
    ) -> Result<(), ForgeInstallerError> {
        let path = &artifact.relative_path;
        if self.sources.contains_key(path) && !self.generated.contains_key(path) {
            self.input(artifact)
        } else {
            self.output(artifact, step).map(drop)
        }
    }

    /// Loaders find these files by rules of their own. So every archive stays, and of the other files only those that
    /// no further step reads.
    fn bind_runtime(&mut self, libraries: &mut Vec<Library>) -> Vec<GeneratedRuntimeFile> {
        let derivation = ProcessorDerivation(Arc::new(()));
        let mut runtime = Vec::new();
        for (path, file) in &self.generated {
            let listed = self.listed.get(path);
            let archive = [".jar", ".zip"]
                .iter()
                .any(|extension| path.as_str().ends_with(extension));
            if listed.is_none() {
                if !archive && file.steps.len() > 1 {
                    continue;
                }
                libraries.push(Library {
                    name: file.coordinate.clone(),
                    downloads: Some(LibraryDownload {
                        artifact: Some(LibraryArtifact {
                            path: path.as_str().to_string(),
                            sha1: file.sha1.map(hex::encode).unwrap_or_default(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            }
            runtime.push(GeneratedRuntimeFile {
                path: path.clone(),
                expectation: file
                    .sha1
                    .map(BoundProcessorOutputExpectation::ProviderSha1)
                    .unwrap_or_else(|| {
                        BoundProcessorOutputExpectation::Derived(derivation.clone())
                    }),
                expected_size: listed.and_then(|(_, size)| *size),
            });
        }
        runtime
    }
}

/// The client steps run as the installer names them, so that a new tool or argument needs no change here.
fn bind_forge_processor_plan(
    installer: &[u8],
    minecraft_version: &str,
    profile: &InstallProfileDeclarations,
    libraries: &mut Vec<Library>,
    embedded: &[AuthenticatedEmbeddedMavenArtifact],
) -> Result<BoundProcessorPlan, ForgeInstallerError> {
    let mut data = ClientData {
        declared: &profile.data,
        values: BTreeMap::new(),
    };
    let mut files = ClientFiles::of(libraries, embedded)?;
    let client: Vec<_> = profile
        .processors
        .iter()
        .filter(|processor| processor.runs_for_client())
        .collect();
    let mut declared = Vec::with_capacity(client.len());
    for (index, processor) in client.iter().enumerate() {
        let mappings = published_mappings_output(&processor.args, minecraft_version)
            .and_then(|output| resolve_processor_output_artifact(output, &mut data).ok());
        let mut outputs = BTreeMap::new();
        if let Some(mappings) = &mappings {
            files.output(mappings, index)?;
        } else {
            for (target, digest) in &processor.outputs {
                let artifact = resolve_processor_output_artifact(target, &mut data)?;
                let sha1 = resolve_processor_output_sha1(digest, &mut data)?;
                files.output(&artifact, index)?.sha1 = Some(sha1);
                outputs.insert(artifact.relative_path, sha1);
            }
        }
        declared.push((mappings, outputs));
    }
    let mut steps = Vec::with_capacity(client.len());
    for ((index, processor), (mappings, outputs)) in client.iter().enumerate().zip(declared) {
        if let Some(mappings) = mappings {
            steps.push(BoundProcessorStep::DownloadMojmaps(mappings.relative_path));
            continue;
        }
        let jar = parse_processor_artifact(&processor.jar)?;
        let classpath = processor
            .classpath
            .iter()
            .map(|coordinate| parse_processor_artifact(coordinate))
            .collect::<Result<Vec<_>, _>>()?;
        for artifact in std::iter::once(&jar).chain(&classpath) {
            files.input(artifact)?;
        }
        let args = processor
            .args
            .iter()
            .map(|arg| parse_processor_argument(arg, index, &mut data, &mut files))
            .collect::<Result<Vec<_>, _>>()?;
        steps.push(BoundProcessorStep::Java(BoundJavaStep {
            jar,
            classpath,
            args,
            outputs,
        }));
    }
    let requested_data = data
        .values
        .values()
        .filter_map(|value| match value {
            BoundProcessorData::InstallerData(path) => Some(path.clone()),
            BoundProcessorData::Artifact(_) | BoundProcessorData::Literal(_) => None,
        })
        .collect::<BTreeSet<_>>();
    Ok(BoundProcessorPlan {
        steps,
        data: data.values,
        installer_data: extract_authenticated_processor_data(installer, &requested_data)?,
        runtime: files.bind_runtime(libraries),
        inputs: files.inputs,
        generated: files.generated.into_keys().collect(),
    })
}

/// Names the output of a step that only downloads the published names of the release. Axial downloads them itself,
/// under Mojang's digest, and later steps read them with or without the changes that `--sanitize` makes.
fn published_mappings_output<'a>(args: &'a [String], minecraft_version: &str) -> Option<&'a str> {
    let mut downloads = false;
    let mut output = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--task" if args.next()? == "DOWNLOAD_MOJMAPS" => downloads = true,
            "--version" if [minecraft_version, "{MINECRAFT_VERSION}"].contains(&args.next()?) => {}
            "--side" if ["client", "{SIDE}"].contains(&args.next()?) => {}
            "--output" => output = Some(args.next()?),
            "--sanitize" => {}
            _ => return None,
        }
    }
    output.filter(|_| downloads)
}

fn validate_processor_bounds(
    profile: &InstallProfileDeclarations,
) -> Result<(), ForgeInstallerError> {
    if profile.processors.len() > MAX_FORGE_PROCESSORS {
        return Err(ForgeInstallerError::TooManyForgeProcessors);
    }
    if profile.data.len() > MAX_FORGE_PROCESSOR_DATA {
        return Err(ForgeInstallerError::TooManyForgeProcessorData);
    }
    let output_count = profile
        .processors
        .iter()
        .try_fold(0_usize, |count, processor| {
            count.checked_add(processor.outputs.len())
        })
        .ok_or(ForgeInstallerError::TooManyForgeProcessorOutputs)?;
    if output_count > MAX_FORGE_PROCESSOR_OUTPUTS {
        return Err(ForgeInstallerError::TooManyForgeProcessorOutputs);
    }
    let mut total = 0_usize;
    let mut account = |value: &str| -> Result<(), ForgeInstallerError> {
        if value.len() > MAX_FORGE_PROCESSOR_STRING_BYTES {
            return Err(ForgeInstallerError::ForgeProcessorDeclarationsTooLarge);
        }
        total = total
            .checked_add(value.len())
            .ok_or(ForgeInstallerError::ForgeProcessorDeclarationsTooLarge)?;
        if total > MAX_FORGE_PROCESSOR_DECLARATION_BYTES {
            return Err(ForgeInstallerError::ForgeProcessorDeclarationsTooLarge);
        }
        Ok(())
    };
    for processor in &profile.processors {
        if processor.classpath.len() > MAX_FORGE_PROCESSOR_CLASSPATH
            || processor.args.len() > MAX_FORGE_PROCESSOR_ARGS
        {
            return Err(ForgeInstallerError::ForgeProcessorDeclarationsTooLarge);
        }
        account(&processor.jar)?;
        for value in processor
            .classpath
            .iter()
            .chain(&processor.args)
            .chain(&processor.sides)
        {
            account(value)?;
        }
        for (target, digest) in &processor.outputs {
            account(target)?;
            account(digest)?;
        }
    }
    for (key, value) in &profile.data {
        account(key)?;
        account(&value.client)?;
    }
    Ok(())
}

fn processor_builtin_token(token: &str) -> Option<ProcessorBuiltinToken> {
    match token {
        "MINECRAFT_JAR" => Some(ProcessorBuiltinToken::MinecraftJar),
        "SIDE" => Some(ProcessorBuiltinToken::Side),
        "MINECRAFT_VERSION" => Some(ProcessorBuiltinToken::MinecraftVersion),
        "ROOT" => Some(ProcessorBuiltinToken::Root),
        "LIBRARY_DIR" => Some(ProcessorBuiltinToken::LibraryDir),
        "INSTALLER" => Some(ProcessorBuiltinToken::Installer),
        _ => None,
    }
}

fn parse_processor_data(value: &str) -> Result<BoundProcessorData, ForgeInstallerError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(ForgeInstallerError::InvalidForgeProcessorData);
    }
    if value.starts_with('[') || value.ends_with(']') {
        let coordinate = exact_delimited(value, '[', ']')
            .ok_or(ForgeInstallerError::InvalidForgeProcessorData)?;
        return parse_processor_artifact(coordinate).map(BoundProcessorData::Artifact);
    }
    if let Some(source_path) = value.strip_prefix('/') {
        if source_path.is_empty() || source_path.starts_with('/') || source_path.contains('\\') {
            return Err(ForgeInstallerError::InvalidForgeProcessorData);
        }
        let path = PortableRelativePath::new_exact(source_path)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorData)?;
        return Ok(BoundProcessorData::InstallerData(path));
    }
    let literal =
        exact_delimited(value, '\'', '\'').ok_or(ForgeInstallerError::InvalidForgeProcessorData)?;
    Ok(BoundProcessorData::Literal(literal.to_string()))
}

fn parse_processor_artifact(
    coordinate: &str,
) -> Result<BoundProcessorArtifact, ForgeInstallerError> {
    if coordinate.is_empty() || coordinate.trim() != coordinate {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    let mut extension_parts = coordinate.split('@');
    let base = extension_parts
        .next()
        .ok_or(ForgeInstallerError::InvalidForgeProcessor)?;
    if extension_parts
        .next()
        .is_some_and(|extension| extension.is_empty())
        || extension_parts.next().is_some()
    {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    let parts = base.split(':').collect::<Vec<_>>();
    if !matches!(parts.len(), 3 | 4) || parts.iter().any(|part| part.is_empty()) {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    let relative_path = PortableRelativePath::from_path(&maven_to_path(coordinate))
        .map_err(|_| ForgeInstallerError::InvalidForgeProcessor)?;
    Ok(BoundProcessorArtifact {
        coordinate: coordinate.to_string(),
        relative_path,
    })
}

fn parse_processor_argument(
    arg: &str,
    step: usize,
    data: &mut ClientData<'_>,
    files: &mut ClientFiles,
) -> Result<BoundProcessorArgument, ForgeInstallerError> {
    if let Some(coordinate) = exact_delimited(arg, '[', ']') {
        let artifact = parse_processor_artifact(coordinate)?;
        files.argument(&artifact, step)?;
        return Ok(BoundProcessorArgument::Artifact(artifact));
    }

    let mut chars = arg.chars();
    let mut quoted = false;
    let mut literal = String::new();
    let mut parts = Vec::new();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                literal.push(
                    chars
                        .next()
                        .ok_or(ForgeInstallerError::InvalidForgeProcessor)?,
                );
            }
            '\'' => quoted = !quoted,
            '{' if !quoted => {
                push_processor_literal(&mut parts, &mut literal);
                let mut token = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(value) => token.push(value),
                        None => return Err(ForgeInstallerError::InvalidForgeProcessor),
                    }
                }
                parts.push(match processor_builtin_token(&token) {
                    Some(builtin) => BoundProcessorArgumentPart::BuiltinToken(builtin),
                    None => {
                        if let BoundProcessorData::Artifact(artifact) = data.get(&token)? {
                            files.argument(artifact, step)?;
                        }
                        BoundProcessorArgumentPart::DataToken(token)
                    }
                });
            }
            value => literal.push(value),
        }
    }
    if quoted {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    push_processor_literal(&mut parts, &mut literal);
    Ok(BoundProcessorArgument::Template(parts))
}

fn push_processor_literal(parts: &mut Vec<BoundProcessorArgumentPart>, literal: &mut String) {
    if !literal.is_empty() {
        parts.push(BoundProcessorArgumentPart::Literal(std::mem::take(literal)));
    }
}

fn resolve_processor_output_artifact(
    value: &str,
    data: &mut ClientData<'_>,
) -> Result<BoundProcessorArtifact, ForgeInstallerError> {
    if let Some(coordinate) = exact_delimited(value, '[', ']') {
        return parse_processor_artifact(coordinate)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorOutput);
    }
    let token =
        exact_delimited(value, '{', '}').ok_or(ForgeInstallerError::InvalidForgeProcessorOutput)?;
    match data.get(token)? {
        BoundProcessorData::Artifact(artifact) => Ok(artifact.clone()),
        BoundProcessorData::InstallerData(_) | BoundProcessorData::Literal(_) => {
            Err(ForgeInstallerError::InvalidForgeProcessorOutput)
        }
    }
}

fn resolve_processor_output_sha1(
    value: &str,
    data: &mut ClientData<'_>,
) -> Result<[u8; 20], ForgeInstallerError> {
    let declared = if let Some(token) = exact_delimited(value, '{', '}') {
        match data.get(token)? {
            BoundProcessorData::Literal(value) => value.as_str(),
            BoundProcessorData::Artifact(_) | BoundProcessorData::InstallerData(_) => {
                return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
            }
        }
    } else {
        exact_delimited(value, '\'', '\'')
            .ok_or(ForgeInstallerError::InvalidForgeProcessorOutput)?
    };
    decode_sha1(declared).ok_or(ForgeInstallerError::InvalidForgeProcessorOutput)
}

fn exact_delimited(value: &str, open: char, close: char) -> Option<&str> {
    value
        .strip_prefix(open)?
        .strip_suffix(close)
        .filter(|inner| !inner.is_empty() && !inner.contains(open) && !inner.contains(close))
}

fn extract_authenticated_processor_data(
    installer: &[u8],
    requested: &BTreeSet<PortableRelativePath>,
) -> Result<BTreeMap<PortableRelativePath, Vec<u8>>, ForgeInstallerError> {
    if requested.is_empty() {
        return Ok(BTreeMap::new());
    }
    let requested_portable = requested
        .iter()
        .map(|path| (portable_path_key(path), path.as_str()))
        .collect::<HashMap<_, _>>();
    if requested_portable.len() != requested.len() {
        return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
    }

    let mut archive = ZipArchive::new(std::io::Cursor::new(installer))?;
    let mut located = BTreeMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let authored_name = entry.name()?;
        let Ok(source_path) = PortableRelativePath::new_exact(&authored_name) else {
            continue;
        };
        let portable = portable_path_key(&source_path);
        let Some(expected) = requested_portable.get(&portable) else {
            continue;
        };
        if authored_name != *expected || entry.is_dir() || authored_name.ends_with('/') {
            return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
        }
        if located.insert(source_path, index).is_some() {
            return Err(ForgeInstallerError::InvalidForgeProcessorData);
        }
    }
    if located.len() != requested.len() {
        return Err(ForgeInstallerError::MissingForgeProcessorData);
    }

    let mut extracted = BTreeMap::new();
    let mut total = 0_u64;
    for (path, index) in located {
        let mut entry = archive.by_index(index)?;
        if entry.size() > MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES {
            return Err(ForgeInstallerError::ForgeProcessorDataEntryTooLarge);
        }
        if entry.size() > MAX_FORGE_PROCESSOR_DATA_TOTAL_BYTES.saturating_sub(total) {
            return Err(ForgeInstallerError::ForgeProcessorDataTooLarge);
        }
        let bytes = read_bounded_entry(
            &mut entry,
            "processor data",
            MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES,
        )
        .map_err(|error| match error {
            ForgeInstallerError::EntryTooLarge { .. } => {
                ForgeInstallerError::ForgeProcessorDataEntryTooLarge
            }
            other => other,
        })?;
        total = total
            .checked_add(bytes.len() as u64)
            .ok_or(ForgeInstallerError::ForgeProcessorDataTooLarge)?;
        if total > MAX_FORGE_PROCESSOR_DATA_TOTAL_BYTES {
            return Err(ForgeInstallerError::ForgeProcessorDataTooLarge);
        }
        extracted.insert(path, bytes);
    }
    Ok(extracted)
}

#[derive(Clone, Copy)]
enum EffectiveProfileShape {
    Modern,
    LegacyVersionInfo,
}

#[derive(Clone, Copy)]
enum RootArtifact {
    Plain,
    Universal,
}

fn validate_effective_version_identity(
    version: &mut LoaderProfileFragment,
    record: &LoaderBuildRecord,
    shape: EffectiveProfileShape,
) -> Result<(), ForgeInstallerError> {
    let valid_parent = version.inherits_from == record.minecraft_version
        || (matches!(shape, EffectiveProfileShape::LegacyVersionInfo)
            && version.inherits_from.is_empty());
    let valid_assets = version.assets.is_empty()
        || (matches!(shape, EffectiveProfileShape::LegacyVersionInfo)
            && legacy_assets_alias_matches(&version.assets, &record.minecraft_version));
    if !names_installed_version(record, &version.id)
        || !valid_parent
        || (!version.kind.is_empty() && version.kind != "release")
        || version.asset_index.is_some()
        || !valid_assets
        || version.downloads.is_some()
        || version.java_version.is_some()
        || version
            .logging
            .as_ref()
            .is_some_and(|logging| *logging != crate::launch::LoggingConf::default())
    {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    version.inherits_from = record.minecraft_version.clone();
    version.assets.clear();
    version.logging = None;
    Ok(())
}

fn legacy_assets_alias_matches(assets: &str, minecraft_version: &str) -> bool {
    if assets == minecraft_version {
        return true;
    }
    let mut parts = assets.split('.');
    let (Some(major), Some(minor), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !major.is_empty()
        && !minor.is_empty()
        && major.chars().all(|value| value.is_ascii_digit())
        && minor.chars().all(|value| value.is_ascii_digit())
        && minecraft_version
            .strip_prefix(assets)
            .is_some_and(|suffix| suffix.starts_with('.'))
}

fn validate_modern_install_profile(
    profile: Option<&InstallProfileDeclarations>,
    record: &LoaderBuildRecord,
    expected_spec: i32,
    expected_path: Option<&str>,
) -> Result<(), ForgeInstallerError> {
    let profile = profile.ok_or(ForgeInstallerError::IdentityMismatch)?;
    let valid_path = profile.path.as_deref() == expected_path
        || (record.component_id == LoaderComponentId::Forge
            && record.strategy == LoaderInstallStrategy::ForgeModern
            && expected_spec == 1
            && profile.path.is_none());
    if profile.spec != Some(expected_spec)
        || !profile
            .profile
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(record.component_id.display_name()))
        || !profile
            .version
            .as_deref()
            .is_some_and(|id| names_installed_version(record, id))
        || profile.minecraft.as_deref() != Some(record.minecraft_version.as_str())
        || !valid_path
    {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    Ok(())
}

/// Forge spelled the name of an installed version in several ways.
fn names_installed_version(record: &LoaderBuildRecord, id: &str) -> bool {
    let (minecraft, loader) = (&record.minecraft_version, &record.loader_version);
    match record.component_id {
        LoaderComponentId::Forge => [
            format!("{minecraft}-forge-{loader}"),
            format!("{minecraft}-Forge{loader}"),
            format!("{minecraft}-forge{minecraft}-{loader}"),
            format!("{minecraft}-forge{loader}"),
            format!("Forge{loader}"),
        ]
        .iter()
        .any(|spelling| spelling == id),
        LoaderComponentId::NeoForge => id == format!("neoforge-{loader}"),
        LoaderComponentId::Fabric | LoaderComponentId::Quilt => false,
    }
}

fn validate_legacy_install_profile(
    profile: &LegacyInstallProfile,
    record: &LoaderBuildRecord,
    version: &LoaderProfileFragment,
) -> Result<(), ForgeInstallerError> {
    let minecraft = legacy_profile_minecraft(profile);
    let expected_version_id = format!(
        "{}-forge-{}",
        record.minecraft_version, record.loader_version
    );
    let normalized_library = normalize_legacy_forge_library(
        &profile.install.path,
        &profile.install.file_path,
        minecraft,
    )
    .ok_or(ForgeInstallerError::IdentityMismatch)?;
    let normalized_version_id = normalize_legacy_forge_version_id(&profile.install.path, minecraft)
        .ok_or(ForgeInstallerError::IdentityMismatch)?;
    let expected_root = format!(
        "net.minecraftforge:forge:{}-{}",
        record.minecraft_version, record.loader_version
    );

    if minecraft != record.minecraft_version
        || (!profile.minecraft.is_empty() && profile.minecraft != record.minecraft_version)
        || (!profile.install.minecraft.is_empty()
            && profile.install.minecraft != record.minecraft_version)
        || normalized_version_id != expected_version_id
        || version.id != normalized_version_id
        || !normalized_library.starts_with(&format!("{expected_root}:"))
        || !names_installed_version(record, &profile.install.target)
    {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    Ok(())
}

fn validate_component_root_libraries(
    libraries: &[Library],
    record: &LoaderBuildRecord,
    required_artifact: RootArtifact,
) -> Result<(), ForgeInstallerError> {
    let expected = match record.component_id {
        LoaderComponentId::Forge => format!(
            "net.minecraftforge:forge:{}-{}",
            record.minecraft_version, record.loader_version
        ),
        LoaderComponentId::NeoForge => {
            format!("net.neoforged:neoforge:{}", record.loader_version)
        }
        LoaderComponentId::Fabric | LoaderComponentId::Quilt => {
            return Err(ForgeInstallerError::IdentityMismatch);
        }
    };
    let mut roots = HashSet::new();
    let mut required = 0_usize;
    for library in libraries {
        let Some((root, classifier)) = component_root_coordinate(&library.name)? else {
            continue;
        };
        roots.insert(root.to_string());
        if root != expected {
            return Err(ForgeInstallerError::IdentityMismatch);
        }
        if matches!(
            (required_artifact, classifier),
            (RootArtifact::Plain, None) | (RootArtifact::Universal, Some("universal"))
        ) {
            required += 1;
        }
    }
    if roots.len() != 1 || required != 1 {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    Ok(())
}

fn component_root_coordinate(
    coordinate: &str,
) -> Result<Option<(&str, Option<&str>)>, ForgeInstallerError> {
    let coordinate = coordinate
        .split_once('@')
        .map_or(coordinate, |(value, _)| value);
    let mut parts = coordinate.split(':');
    let Some(group) = parts.next() else {
        return Ok(None);
    };
    let Some(artifact) = parts.next() else {
        return Ok(None);
    };
    let recognized = matches!(
        (group, artifact),
        ("net.minecraftforge", "forge")
            | ("net.minecraftforge", "minecraftforge")
            | ("net.neoforged", "neoforge")
    );
    if !recognized {
        return Ok(None);
    }
    let version = parts.next().ok_or(ForgeInstallerError::IdentityMismatch)?;
    let classifier = parts.next();
    if version.is_empty() || classifier.is_some_and(str::is_empty) || parts.next().is_some() {
        return Err(ForgeInstallerError::IdentityMismatch);
    }
    let root_len = coordinate
        .rfind(':')
        .filter(|_| classifier.is_some())
        .unwrap_or(coordinate.len());
    Ok(Some((&coordinate[..root_len], classifier)))
}

fn merge_libraries_by_name(
    primary: &[Library],
    secondary: &[Library],
) -> Result<Vec<Library>, ForgeInstallerError> {
    let mut seen = HashMap::new();
    let mut merged = Vec::with_capacity(primary.len() + secondary.len());

    for library in primary.iter().chain(secondary.iter()) {
        if let Some(existing) = seen.get(&library.name) {
            if !library_covers(existing, library) {
                return Err(ForgeInstallerError::ConflictingLibraryDeclaration {
                    name: library.name.clone(),
                });
            }
        } else {
            seen.insert(library.name.clone(), library.clone());
            merged.push(library.clone());
        }
    }

    Ok(merged)
}

/// Old profiles repeat some libraries with fewer details, or with rules after a declaration without rules.
fn library_covers(first: &Library, repeated: &Library) -> bool {
    fn adds_nothing<T: Default + PartialEq>(first: &T, repeated: &T) -> bool {
        repeated == first || *repeated == T::default()
    }
    adds_nothing(&first.downloads, &repeated.downloads)
        && adds_nothing(&first.url, &repeated.url)
        && (first.rules.is_empty() || first.rules == repeated.rules)
        && first.natives == repeated.natives
        && first.extract == repeated.extract
        && adds_nothing(&first.sha1, &repeated.sha1)
        && adds_nothing(&first.sha256, &repeated.sha256)
        && adds_nothing(&first.checksums, &repeated.checksums)
        && adds_nothing(&first.size, &repeated.size)
}

fn insert_portable_path(
    paths: &mut HashMap<PortablePathKey, String>,
    path: &PortableRelativePath,
) -> Result<bool, ForgeInstallerError> {
    let key = portable_path_key(path);
    match paths.get(&key) {
        Some(existing) if existing == path.as_str() => Ok(false),
        Some(_) => Err(ForgeInstallerError::PortablePathAlias),
        None => {
            paths.insert(key, path.as_str().to_string());
            Ok(true)
        }
    }
}

fn portable_path_key(path: &PortableRelativePath) -> PortablePathKey {
    path.key()
}

fn legacy_root_artifact_path(
    profile: &LegacyInstallProfile,
) -> Result<PortableRelativePath, ForgeInstallerError> {
    let minecraft = legacy_profile_minecraft(profile);
    let normalized_library = normalize_legacy_forge_library(
        &profile.install.path,
        &profile.install.file_path,
        minecraft,
    )
    .ok_or(ForgeInstallerError::InvalidEntryPath)?;
    PortableRelativePath::from_path(&maven_to_path(&normalized_library))
        .map_err(|_| ForgeInstallerError::InvalidEntryPath)
}

fn add_legacy_root_artifact(
    archive: &mut ZipArchive<std::io::Cursor<&[u8]>>,
    profile: &LegacyInstallProfile,
    artifact_path: PortableRelativePath,
    source_entry_counts: &HashMap<String, usize>,
    embedded_casefold: &mut HashMap<PortablePathKey, String>,
    embedded: &mut BTreeMap<PortableRelativePath, Vec<u8>>,
    embedded_total: &mut u64,
) -> Result<(), ForgeInstallerError> {
    let entry_name = profile.install.file_path.trim();
    if entry_name.is_empty() || entry_name.contains('/') || entry_name.contains('\\') {
        return Err(ForgeInstallerError::InvalidEntryPath);
    }
    match source_entry_counts.get(entry_name).copied() {
        Some(1) => {}
        Some(_) => {
            return Err(ForgeInstallerError::DuplicateEntry {
                name: entry_name.to_string(),
            });
        }
        None => {
            return Err(ForgeInstallerError::MissingDeclaredEntry {
                name: entry_name.to_string(),
            });
        }
    }
    let mut entry = archive.by_name(entry_name)?;
    let bytes = read_embedded_entry(&mut entry, entry_name, embedded_total)?;
    let bytes = if profile.install.strip_meta {
        strip_signed_metadata_in_memory(&bytes, entry_name)?
    } else {
        bytes
    };
    if !insert_portable_path(embedded_casefold, &artifact_path)?
        || embedded.insert(artifact_path, bytes).is_some()
    {
        return Err(ForgeInstallerError::ConflictingEmbeddedArtifact);
    }
    Ok(())
}

fn strip_signed_metadata_in_memory(
    data: &[u8],
    name: &str,
) -> Result<Vec<u8>, ForgeInstallerError> {
    let mut source = ZipArchive::new(std::io::Cursor::new(data))?;
    if source.len() > MAX_INSTALLER_ENTRY_COUNT {
        return Err(ForgeInstallerError::TooManyEntries);
    }
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut seen = HashSet::new();
    let mut total = 0_u64;
    for index in 0..source.len() {
        let mut entry = source.by_index(index)?;
        let entry_name = entry.name()?.to_string();
        if is_signed_metadata(&entry_name) {
            continue;
        }
        if !seen.insert(entry_name.clone()) {
            return Err(ForgeInstallerError::DuplicateEntry { name: entry_name });
        }
        if entry.is_dir() || entry_name.ends_with('/') {
            writer.add_directory(&entry_name, SimpleFileOptions::default())?;
            continue;
        }

        let bytes = read_embedded_entry(&mut entry, name, &mut total)?;
        writer.start_file(&entry_name, SimpleFileOptions::default())?;
        writer.write_all(&bytes)?;
    }
    let output = writer.finish()?.into_inner();
    if output.len() as u64 > MAX_INSTALLER_EMBEDDED_ENTRY_BYTES {
        return Err(ForgeInstallerError::EntryTooLarge {
            name: name.to_string(),
        });
    }
    Ok(output)
}

/// A changed archive no longer has the signatures of the original one.
pub(super) fn is_signed_metadata(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper == "META-INF/MANIFEST.MF"
        || upper.ends_with(".SF")
        || upper.ends_with(".RSA")
        || upper.ends_with(".DSA")
}

fn read_bounded_entry(
    file: &mut zip::read::ZipFile<'_, std::io::Cursor<&[u8]>>,
    name: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ForgeInstallerError> {
    if file.size() > max_bytes {
        return Err(ForgeInstallerError::EntryTooLarge {
            name: name.to_string(),
        });
    }
    let mut data = Vec::new();
    let mut bounded = (&mut *file).take(max_bytes + 1);
    bounded.read_to_end(&mut data)?;
    if data.len() as u64 > max_bytes || data.len() as u64 != file.size() {
        return Err(ForgeInstallerError::EntryTooLarge {
            name: name.to_string(),
        });
    }
    Ok(data)
}

fn read_embedded_entry(
    file: &mut zip::read::ZipFile<'_, std::io::Cursor<&[u8]>>,
    name: &str,
    total: &mut u64,
) -> Result<Vec<u8>, ForgeInstallerError> {
    if file.size() > MAX_INSTALLER_EMBEDDED_ENTRY_BYTES {
        return Err(ForgeInstallerError::EntryTooLarge {
            name: name.to_string(),
        });
    }
    if file.size() > MAX_INSTALLER_EMBEDDED_TOTAL_BYTES.saturating_sub(*total) {
        return Err(ForgeInstallerError::EmbeddedEntriesTooLarge);
    }
    let bytes = read_bounded_entry(file, name, MAX_INSTALLER_EMBEDDED_ENTRY_BYTES)?;
    *total = total
        .checked_add(bytes.len() as u64)
        .ok_or(ForgeInstallerError::EmbeddedEntriesTooLarge)?;
    if *total > MAX_INSTALLER_EMBEDDED_TOTAL_BYTES {
        return Err(ForgeInstallerError::EmbeddedEntriesTooLarge);
    }
    Ok(bytes)
}

fn extract_legacy_version_info(install_profile: &[u8]) -> Result<Vec<u8>, ForgeInstallerError> {
    let profile = serde_json::from_slice::<LegacyInstallProfile>(install_profile)?;
    let minecraft = legacy_profile_minecraft(&profile).to_string();
    let mut version_info = profile.version_info;

    if let Some(version_id) = normalize_legacy_forge_version_id(&profile.install.path, &minecraft)
        .or_else(|| (!profile.install.target.is_empty()).then(|| profile.install.target.clone()))
    {
        version_info["id"] = serde_json::Value::String(version_id);
    }

    if let Some(normalized_library) = normalize_legacy_forge_library(
        &profile.install.path,
        &profile.install.file_path,
        &minecraft,
    ) && let Some(libraries) = version_info
        .get_mut("libraries")
        .and_then(|value| value.as_array_mut())
    {
        for library in libraries.iter_mut() {
            if library.get("name").and_then(|value| value.as_str())
                == Some(profile.install.path.as_str())
            {
                library["name"] = serde_json::Value::String(normalized_library.clone());
                break;
            }
        }
    }

    Ok(serde_json::to_vec(&version_info)?)
}

fn legacy_profile_minecraft(profile: &LegacyInstallProfile) -> &str {
    let install_minecraft = profile.install.minecraft.trim();
    if install_minecraft.is_empty() {
        profile.minecraft.trim()
    } else {
        install_minecraft
    }
}

fn normalize_legacy_forge_library(path: &str, file_path: &str, minecraft: &str) -> Option<String> {
    let mut parts = path.split(':');
    let group = parts.next()?;
    let artifact = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    let filename = Path::new(file_path).file_stem()?.to_string_lossy();
    if artifact == "minecraftforge" && !minecraft.trim().is_empty() {
        let classifier = if filename.contains("-universal-") {
            "universal"
        } else if filename.contains("-client-") {
            "client"
        } else if filename.contains("-server-") {
            "server"
        } else {
            return None;
        };
        return Some(format!("{group}:forge:{minecraft}-{version}:{classifier}"));
    }

    let prefix = format!("{artifact}-{version}-");
    let classifier = filename.strip_prefix(&prefix)?;
    if classifier.is_empty() {
        return None;
    }
    Some(format!("{group}:{artifact}:{version}:{classifier}"))
}

fn normalize_legacy_forge_version_id(path: &str, minecraft: &str) -> Option<String> {
    let mut parts = path.split(':');
    let _group = parts.next()?;
    let artifact = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if artifact == "minecraftforge" && !minecraft.trim().is_empty() {
        return Some(format!("{minecraft}-forge-{version}"));
    }
    let index = version.find('-')?;
    if index == 0 || index + 1 >= version.len() {
        return None;
    }
    Some(format!(
        "{}-forge-{}",
        &version[..index],
        &version[index + 1..]
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        AuthenticatedForgeInstallerPlan, BoundForgeInstallExecution, BoundForgeInstallerPlan,
        BoundProcessorNetworkInput, BoundProcessorPlan, ForgeInstallerError,
        MAX_INSTALLER_EMBEDDED_ENTRY_BYTES, MAX_INSTALLER_PROFILE_ENTRY_BYTES,
        bind_authenticated_installer_plan, merge_libraries_by_name, normalize_legacy_forge_library,
        normalize_legacy_forge_version_id, plan_authenticated_installer,
    };
    use crate::download::ExactLibraryDownloadProof;
    use crate::known_good_libraries::LibraryAcquisition;
    use crate::launch::Library;
    use crate::loaders::source::VerifiedLoaderSource;
    use crate::loaders::types::{
        LoaderArtifactKind, LoaderBuildMetadata, LoaderBuildRecord, LoaderBuildSubjectKind,
        LoaderComponentId, LoaderInstallSource, LoaderInstallStrategy, LoaderInstallability,
    };
    use crate::loaders::{build_id_for, installed_version_id_for};
    use crate::portable_path::PortableRelativePath;
    use std::io::{Cursor, Read, Write};
    use zip::write::SimpleFileOptions;

    fn typed_plan(bound: &BoundForgeInstallerPlan) -> &BoundProcessorPlan {
        bound.processors().expect("typed processor plan")
    }

    fn assert_installer_declaration_transition(bound: BoundForgeInstallerPlan) {
        bound
            .into_install_execution()
            .expect("bind installer declarations")
            .into_network_install()
            .expect("classify installer declarations without I/O");
    }

    #[test]
    fn normalizes_legacy_forge_coordinates_across_naming_eras() {
        for (path, minecraft, file, version_id, library) in [
            (
                "net.minecraftforge:forge:1.2.4-2.0.0.68",
                "",
                "forge-1.2.4-2.0.0.68-universal.zip",
                "1.2.4-forge-2.0.0.68",
                "net.minecraftforge:forge:1.2.4-2.0.0.68:universal",
            ),
            (
                "net.minecraftforge:minecraftforge:9.11.1.1345",
                "1.6.4",
                "minecraftforge-universal-1.6.4-9.11.1.1345.jar",
                "1.6.4-forge-9.11.1.1345",
                "net.minecraftforge:forge:1.6.4-9.11.1.1345:universal",
            ),
        ] {
            assert_eq!(
                normalize_legacy_forge_version_id(path, minecraft).as_deref(),
                Some(version_id)
            );
            assert_eq!(
                normalize_legacy_forge_library(path, file, minecraft).as_deref(),
                Some(library)
            );
        }
    }

    #[test]
    fn binds_representative_real_format_forge_neoforge_and_legacy_profiles() {
        let forge = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, install) = modern_binding_profiles(&forge);
        let bound = bind_modern_fixture_with_entries(&forge, &version, &install, &[])
            .expect("modern Forge binding");
        assert_installer_declaration_transition(bound);

        let neoforge = binding_record(
            LoaderComponentId::NeoForge,
            LoaderInstallStrategy::NeoForgeModern,
            "1.21.5",
            "21.5.74",
        );
        let (version, install) = modern_binding_profiles(&neoforge);
        let bound = bind_modern_fixture_with_entries(&neoforge, &version, &install, &[])
            .expect("modern NeoForge binding");
        assert_installer_declaration_transition(bound);

        let legacy = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.7.10",
            "10.13.4.1614-1.7.10",
        );
        let install = legacy_binding_profile(&legacy);
        let bound = bind_legacy_fixture_plan(&legacy, &install).expect("legacy Forge binding");
        assert_installer_declaration_transition(bound);

        let legacy_assets_alias = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.8.9",
            "11.15.1.2318-1.8.9",
        );
        let install = legacy_binding_profile(&legacy_assets_alias);
        bind_legacy_fixture(&legacy_assets_alias, &install)
            .expect("legacy Forge base-assets alias binding");

        let later_legacy = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.12.2",
            "14.23.5.2859",
        );
        let (version, install) = later_legacy_binding_profiles(&later_legacy);
        let bound = bind_modern_fixture_with_entries(&later_legacy, &version, &install, &[])
            .expect("later legacy Forge binding");
        assert_installer_declaration_transition(bound);
    }

    #[test]
    fn classifies_empty_server_only_and_true_legacy_processor_work() {
        let forge = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, install) = modern_binding_profiles(&forge);
        let empty = bind_modern_fixture_with_entries(&forge, &version, &install, &[])
            .expect("empty Forge profile");
        assert!(empty.processors().is_none());
        let mut server_only = install;
        server_only["processors"] = serde_json::json!([
            {"sides":["server"]},
            {"sides":["extract"]}
        ]);
        let server_only = bind_modern_fixture_with_entries(&forge, &version, &server_only, &[])
            .expect("server-only Forge profile");
        assert!(server_only.processors().is_none());

        let legacy = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.7.10",
            "10.13.4.1614-1.7.10",
        );
        let legacy_profile = legacy_binding_profile(&legacy);
        let legacy_bound =
            bind_legacy_fixture_plan(&legacy, &legacy_profile).expect("true legacy profile");
        assert!(legacy_bound.processors().is_none());
        assert!(matches!(
            legacy_bound.into_install_execution(),
            Ok(BoundForgeInstallExecution::Continue(_))
        ));

        let mut hybrid = legacy_profile;
        hybrid["processors"] = serde_json::json!([{"sides":["client"]}]);
        assert!(matches!(
            bind_legacy_fixture(&legacy, &hybrid),
            Err(ForgeInstallerError::InvalidForgeProcessor)
        ));
    }

    #[test]
    fn forge_binding_seals_client_outputs_and_ignores_server_only_processors() {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, mut install) = modern_binding_profiles(&record);
        install["data"] = serde_json::json!({
            "BINPATCH": {"client": "/data/client.lzma"},
            "PATCHED": {"client": "[net.minecraftforge:forge:1.21.5-55.0.0:client]"},
            "PATCHED_SHA": {"client": "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"},
            "SERVER_ONLY": {"server": "/data/server.lzma"}
        });
        install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .extend([serde_json::json!({
                "name": "net.minecraftforge:binarypatcher:1.1.1:fatjar",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            })]);
        install["processors"] = serde_json::json!([
            {
                "jar": "net.minecraftforge:binarypatcher:1.1.1:fatjar",
                "args": ["{BINPATCH}", "{PATCHED}"],
                "sides": ["client"],
                "outputs": {"{PATCHED}": "{PATCHED_SHA}"}
            },
            {
                "args": ["{SERVER_ONLY}"],
                "sides": ["server"]
            },
            {
                "args": ["{SERVER_ONLY}"],
                "sides": ["extract"]
            }
        ]);

        let bound = bind_modern_fixture_with_entries(
            &record,
            &version,
            &install,
            &[("data/client.lzma", b"patches")],
        )
        .expect("authenticated Forge processor plan");
        let processor_plan = typed_plan(&bound);
        assert_eq!(processor_plan.steps.len(), 1);
        assert_eq!(processor_plan.runtime.len(), 1);
        assert_eq!(processor_plan.installer_data.len(), 1);
    }

    #[test]
    fn installers_of_every_generation_keep_the_files_that_their_loader_reads() {
        let fixtures: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/installer-recipes.json"))
                .unwrap();
        let mut bound = Vec::new();
        for mut fixture in fixtures {
            let (component, strategy) = if fixture["neoforge"] == true {
                (
                    LoaderComponentId::NeoForge,
                    LoaderInstallStrategy::NeoForgeModern,
                )
            } else {
                (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern)
            };
            let record = binding_record(
                component,
                strategy,
                fixture["minecraft"].as_str().unwrap(),
                fixture["loader"].as_str().unwrap(),
            );
            let (mut version, mut install) = (fixture["version"].take(), fixture["install"].take());
            let entries = embed_small_roots(&mut version, &mut install);
            let bind = |install: &serde_json::Value| {
                let bound =
                    bind_modern_fixture_with_entries(&record, &version, install, &borrow(&entries))
                        .expect(&record.version_id);
                let kept: Vec<_> = typed_plan(&bound)
                    .runtime
                    .iter()
                    .map(|file| {
                        let name = file.path.as_str().rsplit('/').next().unwrap();
                        let proven = matches!(
                            file.expectation,
                            super::BoundProcessorOutputExpectation::ProviderSha1(_)
                        );
                        (name.to_owned(), proven)
                    })
                    .collect();
                assert_installer_declaration_transition(bound);
                kept
            };
            let kept = bind(&install);

            // The next build may come with another tool and other arguments.
            for step in install["processors"].as_array_mut().unwrap() {
                let args = step["args"].as_array_mut().unwrap();
                args.insert(0, "--new=[a-z]".into());
                args.push("'{literal}'".into());
            }
            assert_eq!(bind(&install), kept);
            bound.push(kept);
        }
        let expected: [&[(&str, bool)]; 11] = [
            &[
                ("client-1.13.2-20190213.203750-srg.jar", false),
                ("client-1.13.2-extra.jar", true),
                ("client-1.13.2-slim.jar", true),
                ("forge-1.13.2-25.0.223-client.jar", true),
            ],
            &[
                ("client-1.14.4-20190829.143755-srg.jar", false),
                ("client-1.14.4-extra-stable.jar", true),
                ("client-1.14.4-slim-stable.jar", true),
                ("forge-1.14.4-28.2.26-client.jar", true),
            ],
            &[
                ("client-1.17.1-20210706.113038-extra.jar", true),
                ("client-1.17.1-20210706.113038-slim.jar", true),
                ("client-1.17.1-20210706.113038-srg.jar", false),
                ("forge-1.17.1-37.1.1-client.jar", false),
            ],
            &[
                ("client-1.20.3-20231205.124940-srg.jar", true),
                ("forge-1.20.3-49.0.2-client.jar", true),
            ],
            &[
                ("mcp_config-1.20.6-20240429.135109-mappings.tsrg", true),
                ("client-1.20.6-official.jar", true),
                ("forge-1.20.6-50.2.17-client.jar", true),
            ],
            &[
                ("client-1.21.11-official.jar", true),
                ("forge-1.21.11-61.2.6-client.jar", true),
            ],
            &[("forge-26.1-62.0.9-client.jar", true)],
            &[
                ("client-1.20.3-20231205.165107-extra.jar", false),
                ("client-1.20.3-20231205.165107-slim.jar", false),
                ("client-1.20.3-20231205.165107-srg.jar", false),
                ("neoforge-20.3.8-beta-client.jar", false),
            ],
            &[
                ("client-1.21.9-20250930.151910-extra.jar", false),
                ("client-1.21.9-20250930.151910-slim.jar", false),
                ("client-1.21.9-20250930.151910-srg.jar", false),
                ("neoforge-21.9.16-beta-client.jar", false),
            ],
            &[("minecraft-client-patched-21.11.48.jar", false)],
            &[("minecraft-client-patched-26.4.1.5-beta.jar", false)],
        ];
        for (kept, expected) in bound.iter().zip(expected) {
            let kept: Vec<_> = kept
                .iter()
                .map(|(name, proven)| (name.as_str(), *proven))
                .collect();
            assert_eq!(kept, expected);
        }
        assert_eq!(bound.len(), expected.len());
    }

    #[test]
    fn reconstruction_skips_only_processors_with_exact_terminal_sizes() {
        let (record, mut version, install) = forge_processor_fixture();
        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("incomplete terminal authority");
        let BoundForgeInstallExecution::Run(execution) =
            bound.into_install_execution().expect("bound execution")
        else {
            panic!("typed processor execution");
        };
        assert!(!execution.has_exact_terminal_declarations());

        version["libraries"][1]["sha1"] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        version["libraries"][1]["size"] = 9.into();
        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("exact terminal authority");
        let BoundForgeInstallExecution::Run(execution) =
            bound.into_install_execution().expect("bound execution")
        else {
            panic!("typed processor execution");
        };
        assert!(execution.has_exact_terminal_declarations());

        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("exact reconstruction authority");
        let sources = bound
            .into_install_execution()
            .expect("bound execution")
            .into_reconstruction_sources()
            .expect("source-only reconstruction transition");
        let (pending, jobs, _) = sources.into_parts();
        let proofs = jobs
            .into_iter()
            .filter_map(|job| {
                let (plan, acquisition) = job.into_parts();
                if acquisition == LibraryAcquisition::ExactDeclaration {
                    return None;
                }
                let sha1 = if plan.expected.sha1.is_some() {
                    [0xbb; 20]
                } else {
                    [5; 20]
                };
                Some(ExactLibraryDownloadProof::new_bound_for_test(
                    plan.relative_path,
                    plan.is_native,
                    plan.source_url.expect("fresh source URL"),
                    plan.expected.clone(),
                    plan.expected.size.unwrap_or(7),
                    sha1,
                ))
            })
            .collect();
        let BoundForgeInstallExecution::Run(execution) = pending
            .complete_sources(proofs)
            .expect("authenticated reconstruction sources")
        else {
            panic!("typed processor reconstruction");
        };
        let processor_path = PortableRelativePath::new("example/processor/1.0/processor-1.0.jar")
            .expect("processor path");
        assert!(matches!(
            execution.continuation.network_input_source(&processor_path),
            Ok(BoundProcessorNetworkInput::ReconstructionWorkspace)
        ));
        let continuation = match execution.into_declared_reconstruction() {
            Ok(continuation) => continuation,
            Err(_) => panic!("exact terminal reconstruction"),
        };
        let input = continuation
            .into_reconstruction_receipt_input()
            .expect("declared terminal reconstruction input");
        assert_eq!(
            input
                .libraries
                .get(
                    &PortableRelativePath::new(
                        "net/minecraftforge/forge/1.21.5-55.0.0/forge-1.21.5-55.0.0-client.jar",
                    )
                    .expect("terminal path"),
                )
                .map(|(_, _, size)| size),
            Some(9)
        );
    }

    #[test]
    fn live_processor_network_input_requires_its_retained_source() {
        let (record, version, install) = forge_processor_fixture();
        let execution = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("live processor authority")
            .into_install_execution()
            .expect("live processor execution");
        let network = execution
            .into_network_install()
            .expect("live network transition");
        let (pending, jobs) = network.into_parts();
        let sources = jobs
            .into_iter()
            .map(|classified| {
                let (job, _) = classified.into_parts();
                let sha1 = if job.expected.sha1.is_some() {
                    [0xbb; 20]
                } else {
                    [5; 20]
                };
                crate::download::library_source::RetainedLibraryComponentSource::from_test_identity(
                    job.relative_path,
                    job.is_native,
                    job.url,
                    job.expected.clone(),
                    job.expected.size.unwrap_or(7),
                    sha1,
                )
            })
            .collect();
        let BoundForgeInstallExecution::Run(execution) = pending
            .complete_network(sources)
            .expect("complete live retained sources")
        else {
            panic!("live processor execution");
        };
        let missing = PortableRelativePath::new("example/missing/1/missing-1.jar")
            .expect("missing processor path");
        assert!(
            execution
                .continuation
                .network_input_source(&missing)
                .is_err()
        );
    }

    #[test]
    fn an_installer_without_a_shim_can_make_files_too() {
        let forge = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.12.2",
            "14.23.5.2859",
        );
        let (version, mut install) = later_legacy_binding_profiles(&forge);
        install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .push(serde_json::json!({
                "name": "example:processor:1.0",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            }));
        install["data"] = serde_json::json!({
            "PATCHED": {"client": "[net.minecraftforge:forge:1.12.2-14.23.5.2859]"},
            "PATCHED_SHA": {"client": "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"}
        });
        install["processors"] = serde_json::json!([{
            "jar": "example:processor:1.0",
            "args": ["{PATCHED}"],
            "outputs": {"{PATCHED}": "{PATCHED_SHA}"}
        }]);
        let bound = bind_modern_fixture_with_entries(&forge, &version, &install, &[])
            .expect("spec-zero Forge authority");
        assert!(bound.processors().is_some());
    }

    #[test]
    fn processor_maps_reject_duplicate_keys_without_echoing_them() {
        for json in [
            r#"{"data":{"PRIVATE":{"client":"'a'"},"PRIVATE":{"client":"'b'"}}}"#,
            r#"{"processors":[{"outputs":{"{PRIVATE}":"a","{PRIVATE}":"b"}}]}"#,
        ] {
            let error = serde_json::from_str::<super::InstallProfileDeclarations>(json)
                .expect_err("duplicate map key");
            assert!(!error.to_string().contains("PRIVATE"));
        }
    }

    #[test]
    fn processor_binding_rejects_bad_outputs_and_argument_tokens() {
        let (record, version, install) = forge_processor_fixture();
        let mut cases = Vec::new();

        let mut bad_digest = install.clone();
        bad_digest["processors"][0]["outputs"]["{PATCHED}"] = "not-a-sha1".into();
        cases.push(bad_digest);
        let mut unquoted_digest = install.clone();
        unquoted_digest["processors"][0]["outputs"]["{PATCHED}"] =
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        cases.push(unquoted_digest);
        let mut unknown_token = install.clone();
        unknown_token["processors"][0]["args"] = serde_json::json!(["{UNKNOWN}"]);
        cases.push(unknown_token);
        let mut unquoted_data = install.clone();
        unquoted_data["data"]["PATCHED_SHA"]["client"] = "raw-literal".into();
        cases.push(unquoted_data);
        let mut unsafe_target = install.clone();
        unsafe_target["processors"][0]["outputs"] = serde_json::json!({
            "[example:output:..]":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        });
        cases.push(unsafe_target);
        let mut undeclared_input = install.clone();
        undeclared_input["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .retain(|library| library["name"] != "example:processor:1.0");
        cases.push(undeclared_input);

        for case in cases {
            assert!(bind_modern_fixture_with_entries(&record, &version, &case, &[]).is_err());
        }
    }

    #[test]
    fn processor_binding_requires_selected_current_environment_input_contracts() {
        let (record, version, install) = forge_processor_fixture();

        let mut rule_excluded = install.clone();
        rule_excluded["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .last_mut()
            .expect("processor library")["rules"] = serde_json::json!([{"action":"disallow"}]);

        let mut divergent_path = install.clone();
        *divergent_path["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .last_mut()
            .expect("processor library") = serde_json::json!({
            "name":"example:processor:1.0",
            "downloads":{"artifact":{
                "path":"example/other/1.0/other-1.0.jar",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "url":"https://example.test/other.jar"
            }}
        });

        for invalid in [rule_excluded, divergent_path] {
            assert!(matches!(
                bind_modern_fixture_with_entries(&record, &version, &invalid, &[]),
                Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract)
            ));
        }
    }

    #[test]
    fn processor_binding_accepts_retained_authenticated_embedded_input() {
        let (record, version, mut install) = forge_processor_fixture();
        *install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .last_mut()
            .expect("processor library") = serde_json::json!({"name":"example:processor:1.0"});

        let bound = bind_modern_fixture_with_entries(
            &record,
            &version,
            &install,
            &[(
                "maven/example/processor/1.0/processor-1.0.jar",
                b"processor",
            )],
        )
        .expect("embedded processor input contract");
        let plan = typed_plan(&bound);
        assert!(matches!(
            plan.inputs.values().next().expect("bound input"),
            super::BoundProcessorInputSource::Embedded
        ));
    }

    #[test]
    fn processor_binding_rejects_case_drifted_dependency_authority() {
        let (record, version, install) = forge_processor_fixture();

        let mut jar_alias = install.clone();
        jar_alias["processors"][0]["jar"] = "Example:processor:1.0".into();
        let Err(jar_alias_error) =
            bind_modern_fixture_with_entries(&record, &version, &jar_alias, &[])
        else {
            panic!("case-drifted processor jar was accepted");
        };
        assert!(
            matches!(jar_alias_error, ForgeInstallerError::PortablePathAlias),
            "unexpected static error variant: {jar_alias_error:?}"
        );

        let mut classpath_alias = install.clone();
        classpath_alias["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .push(serde_json::json!({
                "name":"example:support:1.0",
                "sha1":"cccccccccccccccccccccccccccccccccccccccc"
            }));
        classpath_alias["processors"][0]["classpath"] = serde_json::json!(["Example:support:1.0"]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &classpath_alias, &[]),
            Err(ForgeInstallerError::PortablePathAlias)
        ));

        let mut current_output_alias = install.clone();
        current_output_alias["data"]["PATCHED_ALIAS"] = serde_json::json!({
            "client":"[net.minecraftforge:Forge:1.21.5-55.0.0:client]"
        });
        current_output_alias["processors"][0]["args"] = serde_json::json!(["{PATCHED_ALIAS}"]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &current_output_alias, &[]),
            Err(ForgeInstallerError::PortablePathAlias)
        ));
    }

    #[test]
    fn processor_binding_enforces_installer_data_source_and_size_bounds() {
        let (record, version, mut install) = forge_processor_fixture();
        install["data"]["BINPATCH"] = serde_json::json!({"client":"/data/client.lzma"});
        install["processors"][0]["args"] = serde_json::json!(["{BINPATCH}", "{PATCHED}"]);

        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &install, &[]),
            Err(ForgeInstallerError::MissingForgeProcessorData)
        ));
        assert!(matches!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &install,
                &[("Data/client.lzma", b"alias")],
            ),
            Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        ));
        let oversized = vec![b'x'; (super::MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES + 1) as usize];
        assert!(matches!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &install,
                &[("data/client.lzma", oversized.as_slice())],
            ),
            Err(ForgeInstallerError::ForgeProcessorDataEntryTooLarge)
        ));
    }

    #[test]
    fn processor_binding_enforces_declaration_count_and_aggregate_data_bounds() {
        let (record, version, install) = forge_processor_fixture();
        let mut too_many = install.clone();
        too_many["processors"] = serde_json::Value::Array(
            (0..=super::MAX_FORGE_PROCESSORS)
                .map(|_| serde_json::json!({"sides":["server"]}))
                .collect(),
        );
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &too_many, &[]),
            Err(ForgeInstallerError::TooManyForgeProcessors)
        ));
        let too_many_data =
            serde_json::from_value::<super::InstallProfileDeclarations>(serde_json::json!({
                "data": (0..=super::MAX_FORGE_PROCESSOR_DATA)
                    .map(|index| (format!("D{index}"), serde_json::json!({"client":"'x'"})))
                    .collect::<serde_json::Map<_, _>>()
            }))
            .expect("processor data declarations");
        assert!(matches!(
            super::validate_processor_bounds(&too_many_data),
            Err(ForgeInstallerError::TooManyForgeProcessorData)
        ));
        let too_many_outputs =
            serde_json::from_value::<super::InstallProfileDeclarations>(serde_json::json!({
                "processors":[{
                    "sides":["server"],
                    "outputs": (0..=super::MAX_FORGE_PROCESSOR_OUTPUTS)
                        .map(|index| (
                            format!("[g:a{index}:1]"),
                            serde_json::Value::String(
                                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()
                            )
                        ))
                        .collect::<serde_json::Map<_, _>>()
                }]
            }))
            .expect("processor output declarations");
        assert!(matches!(
            super::validate_processor_bounds(&too_many_outputs),
            Err(ForgeInstallerError::TooManyForgeProcessorOutputs)
        ));
        let too_many_args =
            serde_json::from_value::<super::InstallProfileDeclarations>(serde_json::json!({
                "processors":[{
                    "args": vec!["x"; super::MAX_FORGE_PROCESSOR_ARGS + 1],
                    "sides":["server"]
                }]
            }))
            .expect("processor argument declarations");
        assert!(matches!(
            super::validate_processor_bounds(&too_many_args),
            Err(ForgeInstallerError::ForgeProcessorDeclarationsTooLarge)
        ));

        let mut aggregate = install.clone();
        for index in 0..5 {
            aggregate["data"][format!("FILE_{index}")] =
                serde_json::json!({"client":format!("/data/{index}.bin")});
        }
        aggregate["processors"][0]["args"] = serde_json::Value::Array(
            (0..5)
                .map(|index| serde_json::Value::String(format!("{{FILE_{index}}}")))
                .chain([serde_json::Value::String("{PATCHED}".to_string())])
                .collect(),
        );
        let bytes = vec![b'x'; 900];
        let entries = (0..5)
            .map(|index| (format!("data/{index}.bin"), bytes.as_slice()))
            .collect::<Vec<_>>();
        let borrowed = entries
            .iter()
            .map(|(name, bytes)| (name.as_str(), *bytes))
            .collect::<Vec<_>>();
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &aggregate, &borrowed),
            Err(ForgeInstallerError::ForgeProcessorDataTooLarge)
        ));
    }

    #[test]
    fn modern_binding_rejects_effective_identity_root_and_base_override_drift() {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, install) = modern_binding_profiles(&record);
        let mut variants = Vec::new();

        let mut drift = version.clone();
        drift["id"] = "1.21.5-forge-55.0.1".into();
        variants.push((drift, install.clone()));
        let mut drift = version.clone();
        drift["inheritsFrom"] = "1.21.4".into();
        variants.push((drift, install.clone()));
        let mut drift = version.clone();
        drift["type"] = "snapshot".into();
        variants.push((drift, install.clone()));
        let mut drift = version.clone();
        drift["libraries"] = serde_json::json!([]);
        let mut install_without_roots = install.clone();
        install_without_roots["libraries"] = serde_json::json!([]);
        variants.push((drift, install_without_roots));
        let mut drift = version.clone();
        drift["libraries"][0]["name"] = "net.minecraftforge:forge:1.21.5-55.0.1:universal".into();
        variants.push((drift, install.clone()));
        let mut drift = version.clone();
        drift["libraries"] = serde_json::json!([
            {"name":"net.minecraftforge:forge:1.21.5-55.0.0:universal"},
            {"name":"net.neoforged:neoforge:21.5.74:universal"}
        ]);
        variants.push((drift, install.clone()));
        let mut drift = version.clone();
        drift["libraries"] = serde_json::json!([
            {"name":"net.minecraftforge:forge:1.21.5-55.0.0:universal"},
            {"name":"net.minecraftforge:forge:1.21.5-55.0.0:universal@zip"}
        ]);
        variants.push((drift, install.clone()));

        for (field, value) in [
            ("assetIndex", serde_json::json!({})),
            ("assets", serde_json::json!("legacy")),
            ("downloads", serde_json::json!({})),
            ("javaVersion", serde_json::json!({})),
            (
                "logging",
                serde_json::json!({
                    "client": {
                        "argument": "-Dlog.config=hostile",
                        "file": {"id":"hostile.xml"}
                    }
                }),
            ),
        ] {
            let mut drift = version.clone();
            drift[field] = value;
            variants.push((drift, install.clone()));
        }

        for (version, install) in variants {
            assert!(bind_modern_fixture(&record, &version, &install).is_err());
        }
    }

    #[test]
    fn modern_forge_binds_null_or_absent_path_with_exact_profile_and_root_identity() {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.20.1",
            "47.4.10",
        );
        // Forge 47.4.10 has a null path and declares its universal root only in
        // install_profile.json. Processor admission remains a separate check.
        let version = serde_json::json!({
            "id": "1.20.1-forge-47.4.10",
            "inheritsFrom": "1.20.1",
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": []
        });
        let mut install = serde_json::json!({
            "spec": 1,
            "profile": "forge",
            "version": "1.20.1-forge-47.4.10",
            "minecraft": "1.20.1",
            "path": null,
            "libraries": [{"name":"net.minecraftforge:forge:1.20.1-47.4.10:universal"}],
            "processors": []
        });
        for omit_path in [false, true] {
            if omit_path {
                install.as_object_mut().unwrap().remove("path");
            }
            assert!(bind_modern_fixture(&record, &version, &install).is_ok());

            for (field, value) in [
                ("minecraft", "1.20.2"),
                ("version", "1.20.1-forge-47.4.11"),
                ("path", "net.minecraftforge:forge:1.20.1-47.4.11:shim"),
                ("path", ""),
            ] {
                let mut drift = install.clone();
                drift[field] = value.into();
                assert!(matches!(
                    bind_modern_fixture(&record, &version, &drift),
                    Err(ForgeInstallerError::IdentityMismatch)
                ));
            }
            let mut drift = install.clone();
            drift["libraries"][0]["name"] =
                "net.minecraftforge:forge:1.20.1-47.4.11:universal".into();
            assert!(matches!(
                bind_modern_fixture(&record, &version, &drift),
                Err(ForgeInstallerError::IdentityMismatch)
            ));
            let mut drift = version.clone();
            drift["inheritsFrom"] = "1.20.2".into();
            assert!(matches!(
                bind_modern_fixture(&record, &drift, &install),
                Err(ForgeInstallerError::IdentityMismatch)
            ));
        }
    }

    #[test]
    fn modern_binding_rejects_every_authored_install_identity_field_drift() {
        for record in [
            binding_record(
                LoaderComponentId::Forge,
                LoaderInstallStrategy::ForgeModern,
                "1.21.5",
                "55.0.0",
            ),
            binding_record(
                LoaderComponentId::NeoForge,
                LoaderInstallStrategy::NeoForgeModern,
                "1.21.5",
                "21.5.74",
            ),
        ] {
            let (version, install) = modern_binding_profiles(&record);
            for (field, value) in [
                ("spec", serde_json::json!(99)),
                ("profile", serde_json::json!("wrong")),
                ("version", serde_json::json!("wrong")),
                ("minecraft", serde_json::json!("1.21.4")),
                ("path", serde_json::json!("wrong:root:1.0:shim")),
            ] {
                let mut drift = install.clone();
                drift[field] = value;
                assert!(bind_modern_fixture(&record, &version, &drift).is_err());
            }
            for field in ["spec", "profile", "version", "minecraft"] {
                let mut drift = install.clone();
                drift.as_object_mut().expect("install object").remove(field);
                assert!(bind_modern_fixture(&record, &version, &drift).is_err());
            }
            if record.component_id == LoaderComponentId::NeoForge {
                let mut path_presence_drift = install.clone();
                path_presence_drift["path"] =
                    format!("net.neoforged:neoforge:{}:shim", record.loader_version).into();
                assert!(bind_modern_fixture(&record, &version, &path_presence_drift).is_err());
            }
        }
    }

    #[test]
    fn legacy_binding_rejects_path_minecraft_target_and_parent_drift() {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.7.10",
            "10.13.4.1614-1.7.10",
        );
        let profile = legacy_binding_profile(&record);
        let mut variants = Vec::new();

        let mut drift = profile.clone();
        drift["install"]["path"] = "net.minecraftforge:forge:1.7.10-10.13.4.1614-wrong".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["install"]["filePath"] = "forge-wrong-universal.jar".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["install"]["minecraft"] = "1.7.9".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["minecraft"] = "1.7.9".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["install"]["target"] = "1.7.10-ForgeWrong".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["versionInfo"]["inheritsFrom"] = "1.7.9".into();
        variants.push(drift);
        let mut drift = profile.clone();
        drift["versionInfo"]["assets"] = "unrelated-assets".into();
        variants.push(drift);

        for profile in variants {
            assert!(bind_legacy_fixture(&record, &profile).is_err());
        }
    }

    #[test]
    fn pure_plan_retains_legacy_root_forge_library_and_strips_meta_only_when_declared() {
        for (minecraft, forge, strip) in [
            ("1.6.4", "9.11.1.1345", false),
            ("1.5.2", "7.8.1.738", true),
        ] {
            let install_profile = serde_json::json!({
                "versionInfo": {
                    "id": format!("{minecraft}-Forge{forge}"),
                    "libraries": [{ "name": format!("net.minecraftforge:minecraftforge:{forge}") }]
                },
                "install": {
                    "path": format!("net.minecraftforge:minecraftforge:{forge}"),
                    "filePath": format!("minecraftforge-universal-{minecraft}-{forge}.jar"),
                    "target": format!("{minecraft}-Forge{forge}"),
                    "minecraft": minecraft,
                    "stripMeta": strip
                }
            })
            .to_string();
            let forge_jar = zip_with_entries(&[
                ("META-INF/MANIFEST.MF", b"signed manifest".as_slice()),
                ("META-INF/FORGE.SF", b"signature".as_slice()),
                ("META-INF/FORGE.DSA", b"signature".as_slice()),
                ("net/minecraft/client/Minecraft.class", b"class".as_slice()),
            ]);
            let universal = format!("minecraftforge-universal-{minecraft}-{forge}.jar");
            let jar = zip_with_entries(&[
                ("install_profile.json", install_profile.as_bytes()),
                (&universal, forge_jar.as_slice()),
            ]);

            let plan = plan(&jar);
            assert_eq!(plan.strip_client_meta(), strip);
            let installed_jar = embedded_artifact(
                &plan,
                &format!(
                    "net/minecraftforge/forge/{minecraft}-{forge}/forge-{minecraft}-{forge}-universal.jar"
                ),
            );
            if !strip {
                assert_eq!(installed_jar, forge_jar);
            }
            assert!(zip_contains(
                installed_jar,
                "net/minecraft/client/Minecraft.class"
            ));
            for signature in [
                "META-INF/MANIFEST.MF",
                "META-INF/FORGE.SF",
                "META-INF/FORGE.DSA",
            ] {
                assert_eq!(
                    zip_contains(installed_jar, signature),
                    !strip,
                    "{signature}"
                );
            }
        }
    }

    #[test]
    fn pure_plan_retains_modern_embedded_maven_entry() {
        let version_json = br#"{
            "id": "1.21.1-forge-52.1.0",
            "libraries": []
        }"#;
        let install_profile = br#"{
            "spec": 1,
            "profile": "forge",
            "version": "1.21.1-52.1.0",
            "libraries": [{"name":"net.minecraftforge:forge:1.21.1-52.1.0:shim"}],
            "processors": []
        }"#;
        let jar = zip_with_entries(&[
            ("version.json", version_json.as_slice()),
            ("install_profile.json", install_profile.as_slice()),
            (
                "maven/net/minecraftforge/forge/1.21.1-52.1.0/forge-1.21.1-52.1.0-shim.jar",
                b"shim",
            ),
        ]);

        let plan = plan(&jar);
        assert_eq!(
            embedded_artifact(
                &plan,
                "net/minecraftforge/forge/1.21.1-52.1.0/forge-1.21.1-52.1.0-shim.jar",
            ),
            b"shim"
        );
    }

    #[test]
    fn pure_plan_retains_exact_profiles_and_source_bytes() {
        let version_json = br#"{
            "id": "1.21.1-forge-52.1.0",
            "libraries": [{"name":"example:version-lib:1.0"}]
        }"#;
        let install_profile = br#"{
            "libraries": [
                {"name":"example:installer-lib:1.0"},
                {"name":"example:embedded:1.0"}
            ],
            "processors": [{"args":["{ROOT}/output.jar","{INPUT}"]}],
            "data": {
                "INPUT": {"client":"/data/input.bin"},
                "LIB": {"client":"[example:installer-lib:1.0]"}
            }
        }"#;
        let jar = zip_with_entries(&[
            ("version.json", version_json.as_slice()),
            ("install_profile.json", install_profile.as_slice()),
            ("maven/example/embedded/1.0/embedded-1.0.jar", b"jar"),
        ]);

        let plan = plan(&jar);
        assert_eq!(plan.source_bytes(), jar);
        assert_eq!(plan.libraries().len(), 3);
    }

    #[test]
    fn pure_plan_rejects_unsafe_conflicting_and_unbounded_entries() {
        let anonymous = br#"{"id":"forge","libraries":[]}"#.as_slice();
        let declared = br#"{"id":"forge","libraries":[{"name":"example:mod:1.0"}]}"#.as_slice();
        let legacy_profile = br#"{
            "versionInfo": {
                "id": "1.6.4-Forge9.11.1.1345",
                "libraries": [{"name":"net.minecraftforge:minecraftforge:9.11.1.1345"}]
            },
            "install": {
                "path": "net.minecraftforge:minecraftforge:9.11.1.1345",
                "filePath": "minecraftforge-universal-1.6.4-9.11.1.1345.jar",
                "target": "1.6.4-Forge9.11.1.1345",
                "minecraft": "1.6.4"
            }
        }"#;
        let oversized = vec![b'j'; (MAX_INSTALLER_EMBEDDED_ENTRY_BYTES + 1) as usize];
        let cases: [(&str, Vec<u8>, fn(&ForgeInstallerError) -> bool); 8] = [
            (
                "duplicate separator alias",
                zip_with_entries(&[
                    ("version.json", anonymous),
                    ("maven/example/mod.jar", b"first"),
                    (r"maven/example\mod.jar", b"second"),
                ]),
                |error| matches!(error, ForgeInstallerError::InvalidEntryPath),
            ),
            (
                "parent traversal",
                zip_with_entries(&[
                    ("version.json", anonymous),
                    ("maven/../outside.jar", b"outside"),
                ]),
                |error| matches!(error, ForgeInstallerError::InvalidEntryPath),
            ),
            (
                "portable alias",
                zip_with_entries(&[
                    ("version.json", declared),
                    ("maven/example/mod/1.0/mod-1.0.jar", b"first"),
                    ("maven/Example/mod/1.0/mod-1.0.jar", b"second"),
                ]),
                |error| matches!(error, ForgeInstallerError::PortablePathAlias),
            ),
            (
                "legacy root and maven copy",
                zip_with_entries(&[
                    ("install_profile.json", legacy_profile.as_slice()),
                    (
                        "minecraftforge-universal-1.6.4-9.11.1.1345.jar",
                        b"legacy root",
                    ),
                    (
                        "maven/net/minecraftforge/forge/1.6.4-9.11.1.1345/forge-1.6.4-9.11.1.1345-universal.jar",
                        b"maven copy",
                    ),
                ]),
                |error| matches!(error, ForgeInstallerError::ConflictingEmbeddedArtifact),
            ),
            (
                "aggregate embedded bytes",
                zip_with_generated_maven_entries(5, 900),
                |error| matches!(error, ForgeInstallerError::EmbeddedEntriesTooLarge),
            ),
            (
                "entry count",
                zip_with_generated_maven_entries(super::MAX_INSTALLER_ENTRY_COUNT, 0),
                |error| matches!(error, ForgeInstallerError::TooManyEntries),
            ),
            (
                "oversized profile",
                zip_with_entry(
                    "install_profile.json",
                    vec![b' '; (MAX_INSTALLER_PROFILE_ENTRY_BYTES + 1) as usize],
                ),
                |error| matches!(error, ForgeInstallerError::EntryTooLarge { name } if name == "install_profile.json"),
            ),
            (
                "oversized maven entry",
                zip_with_entries(&[
                    ("version.json", declared),
                    ("maven/example/mod/1.0/mod-1.0.jar", oversized.as_slice()),
                ]),
                |error| matches!(error, ForgeInstallerError::EntryTooLarge { name } if name == "example/mod/1.0/mod-1.0.jar"),
            ),
        ];
        for (case, jar, expected) in cases {
            let error = plan_authenticated_installer(VerifiedLoaderSource::from_test_bytes(jar))
                .expect_err(case);
            assert!(expected(&error), "{case}: {error:?}");
        }
    }

    #[test]
    fn verified_installer_source_derives_deterministic_stripped_client_bytes() {
        let base = zip_with_entries(&[
            ("META-INF/MANIFEST.MF", b"signed manifest"),
            ("META-INF/CLIENT.SF", b"signature"),
            ("META-INF/CLIENT.RSA", b"signature"),
            ("client/payload.bin", b"payload"),
        ]);
        let source = super::VerifiedInstallerReceiptSource::from_test(Vec::new(), true);
        let first = source
            .derive_child_client_bytes(&base)
            .expect("stripped client");
        let second = source
            .derive_child_client_bytes(&base)
            .expect("deterministic stripped client");
        assert_eq!(first.bytes(), second.bytes());
        assert!(!zip_contains(first.bytes(), "META-INF/MANIFEST.MF"));
        assert!(!zip_contains(first.bytes(), "META-INF/CLIENT.SF"));
        assert!(!zip_contains(first.bytes(), "META-INF/CLIENT.RSA"));
        let mut archive = zip::ZipArchive::new(Cursor::new(first.bytes())).expect("client zip");
        let mut payload = Vec::new();
        archive
            .by_name("client/payload.bin")
            .expect("retained payload")
            .read_to_end(&mut payload)
            .expect("read retained payload");
        assert_eq!(payload, b"payload");
    }

    #[test]
    fn merge_libraries_by_name_keeps_distinct_versions() {
        let merged = merge_libraries_by_name(
            &[Library {
                name: "net.sf.jopt-simple:jopt-simple:5.0.4".to_string(),
                ..Library::default()
            }],
            &[Library {
                name: "net.sf.jopt-simple:jopt-simple:6.0-alpha-3".to_string(),
                ..Library::default()
            }],
        )
        .expect("distinct library declarations");

        assert_eq!(
            merged
                .into_iter()
                .map(|library| library.name)
                .collect::<Vec<_>>(),
            vec![
                "net.sf.jopt-simple:jopt-simple:5.0.4".to_string(),
                "net.sf.jopt-simple:jopt-simple:6.0-alpha-3".to_string()
            ]
        );
    }

    #[test]
    fn merge_libraries_rejects_same_coordinate_declaration_drift() {
        let primary = Library {
            name: "example:library:1.0".to_string(),
            sha1: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            ..Library::default()
        };
        let mut conflicting = primary.clone();
        conflicting.sha1 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();

        assert!(matches!(
            merge_libraries_by_name(&[primary], &[conflicting]),
            Err(ForgeInstallerError::ConflictingLibraryDeclaration { .. })
        ));
    }

    fn binding_record(
        component_id: LoaderComponentId,
        strategy: LoaderInstallStrategy,
        minecraft_version: &str,
        loader_version: &str,
    ) -> LoaderBuildRecord {
        LoaderBuildRecord {
            subject_kind: LoaderBuildSubjectKind::LoaderBuild,
            component_id,
            component_name: component_id.display_name().to_string(),
            build_id: build_id_for(component_id, minecraft_version, loader_version),
            minecraft_version: minecraft_version.to_string(),
            loader_version: loader_version.to_string(),
            version_id: installed_version_id_for(component_id, minecraft_version, loader_version)
                .expect("canonical installed version id"),
            build_meta: LoaderBuildMetadata::default(),
            strategy,
            artifact_kind: LoaderArtifactKind::InstallerJar,
            installability: LoaderInstallability::Installable,
            install_source: LoaderInstallSource::InstallerJar {
                url: "https://example.test/installer.jar".to_string(),
            },
        }
    }

    fn modern_binding_profiles(
        record: &LoaderBuildRecord,
    ) -> (serde_json::Value, serde_json::Value) {
        let (id, version_libraries, profile, path, install_libraries) = match record.component_id {
            LoaderComponentId::Forge => (
                format!(
                    "{}-forge-{}",
                    record.minecraft_version, record.loader_version
                ),
                serde_json::json!([
                    {"name": format!(
                        "net.minecraftforge:forge:{}-{}:universal",
                        record.minecraft_version, record.loader_version
                    )},
                    {"name": format!(
                        "net.minecraftforge:forge:{}-{}:client",
                        record.minecraft_version, record.loader_version
                    )}
                ]),
                "forge",
                Some(format!(
                    "net.minecraftforge:forge:{}-{}:shim",
                    record.minecraft_version, record.loader_version
                )),
                serde_json::json!([
                    {"name": format!(
                        "net.minecraftforge:forge:{}-{}:universal",
                        record.minecraft_version, record.loader_version
                    )},
                    {"name": format!(
                        "net.minecraftforge:forge:{}-{}:shim",
                        record.minecraft_version, record.loader_version
                    )}
                ]),
            ),
            LoaderComponentId::NeoForge => (
                format!("neoforge-{}", record.loader_version),
                serde_json::json!([
                    {"name": format!(
                        "net.neoforged:neoforge:{}:universal",
                        record.loader_version
                    )}
                ]),
                "NeoForge",
                None,
                serde_json::json!([
                    {"name": format!(
                        "net.neoforged:neoforge:{}:universal",
                        record.loader_version
                    )}
                ]),
            ),
            LoaderComponentId::Fabric | LoaderComponentId::Quilt => {
                unreachable!("installer binding fixture component")
            }
        };
        let version = serde_json::json!({
            "id": id.clone(),
            "inheritsFrom": record.minecraft_version,
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": version_libraries
        });
        let mut install = serde_json::json!({
            "spec": 1,
            "profile": profile,
            "version": id,
            "minecraft": record.minecraft_version,
            "libraries": install_libraries,
            "processors": []
        });
        if let Some(path) = path {
            install["path"] = path.into();
        }
        (version, install)
    }

    fn forge_processor_fixture() -> (LoaderBuildRecord, serde_json::Value, serde_json::Value) {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, mut install) = modern_binding_profiles(&record);
        install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .push(serde_json::json!({
                "name": "example:processor:1.0",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            }));
        install["data"] = serde_json::json!({
            "PATCHED": {"client":"[net.minecraftforge:forge:1.21.5-55.0.0:client]"},
            "PATCHED_SHA": {"client":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"}
        });
        install["processors"] = serde_json::json!([{
            "jar": "example:processor:1.0",
            "args": ["{PATCHED}"],
            "sides": ["client"],
            "outputs": {"{PATCHED}":"{PATCHED_SHA}"}
        }]);
        (record, version, install)
    }

    /// Libraries without an address are inside the official installers. Small files stand in for them.
    fn embed_small_roots(
        version: &mut serde_json::Value,
        install: &mut serde_json::Value,
    ) -> Vec<(String, Vec<u8>)> {
        use sha1::Digest as _;

        let mut entries = vec![("data/client.lzma".to_string(), b"patches".to_vec())];
        let patched = install["data"]["PATCHED"]["client"].clone();
        let mut embedded = std::collections::BTreeMap::new();
        for library in version["libraries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .chain(install["libraries"].as_array_mut().unwrap())
        {
            let made = patched == format!("[{}]", library["name"].as_str().unwrap());
            let artifact = &mut library["downloads"]["artifact"];
            if artifact["url"] == "" && !made {
                let path = artifact["path"].as_str().unwrap().to_owned();
                let bytes = format!("fixture {path}").into_bytes();
                artifact["sha1"] = hex::encode(sha1::Sha1::digest(&bytes)).into();
                artifact["size"] = bytes.len().into();
                embedded.insert(format!("maven/{path}"), bytes);
            }
        }
        entries.extend(embedded);
        entries
    }

    fn borrow(entries: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
        entries
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect()
    }

    fn legacy_binding_profile(record: &LoaderBuildRecord) -> serde_json::Value {
        let version = format!("{}-{}", record.minecraft_version, record.loader_version);
        let assets = if record.minecraft_version == "1.8.9" {
            "1.8"
        } else {
            record.minecraft_version.as_str()
        };
        serde_json::json!({
            "versionInfo": {
                "id": format!("{}-Forge{}", record.minecraft_version, record.loader_version),
                "inheritsFrom": record.minecraft_version,
                "type": "release",
                "assets": assets,
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "libraries": [
                    {"name": format!("net.minecraftforge:forge:{version}")}
                ]
            },
            "install": {
                "path": format!("net.minecraftforge:forge:{version}"),
                "filePath": format!("forge-{version}-universal.jar"),
                "target": format!("{}-Forge{}", record.minecraft_version, record.loader_version),
                "minecraft": record.minecraft_version
            }
        })
    }

    fn later_legacy_binding_profiles(
        record: &LoaderBuildRecord,
    ) -> (serde_json::Value, serde_json::Value) {
        let id = format!(
            "{}-forge-{}",
            record.minecraft_version, record.loader_version
        );
        let root = format!(
            "net.minecraftforge:forge:{}-{}",
            record.minecraft_version, record.loader_version
        );
        (
            serde_json::json!({
                "id": id.clone(),
                "inheritsFrom": record.minecraft_version,
                "type": "release",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "logging": {},
                "libraries": [{"name": root.clone()}]
            }),
            serde_json::json!({
                "spec": 0,
                "profile": "forge",
                "version": id,
                "path": root.clone(),
                "minecraft": record.minecraft_version,
                "libraries": [{"name": root}],
                "processors": []
            }),
        )
    }

    fn bind_modern_fixture(
        record: &LoaderBuildRecord,
        version: &serde_json::Value,
        install: &serde_json::Value,
    ) -> Result<(), ForgeInstallerError> {
        bind_modern_fixture_with_entries(record, version, install, &[]).map(|_| ())
    }

    fn bind_modern_fixture_with_entries(
        record: &LoaderBuildRecord,
        version: &serde_json::Value,
        install: &serde_json::Value,
        extra_entries: &[(&str, &[u8])],
    ) -> Result<super::BoundForgeInstallerPlan, ForgeInstallerError> {
        let version = serde_json::to_vec(version).expect("serialize version profile");
        let install = serde_json::to_vec(install).expect("serialize install profile");
        let mut entries = vec![
            ("version.json", version.as_slice()),
            ("install_profile.json", install.as_slice()),
        ];
        entries.extend_from_slice(extra_entries);
        let jar = zip_with_entries(&entries);
        let authenticated =
            plan_authenticated_installer(VerifiedLoaderSource::from_test_bytes(jar))?;
        bind_authenticated_installer_plan(authenticated, record)
    }

    fn bind_legacy_fixture(
        record: &LoaderBuildRecord,
        install: &serde_json::Value,
    ) -> Result<(), ForgeInstallerError> {
        bind_legacy_fixture_plan(record, install).map(|_| ())
    }

    fn bind_legacy_fixture_plan(
        record: &LoaderBuildRecord,
        install: &serde_json::Value,
    ) -> Result<super::BoundForgeInstallerPlan, ForgeInstallerError> {
        let install_bytes = serde_json::to_vec(install).expect("serialize legacy install profile");
        let file_path = install["install"]["filePath"]
            .as_str()
            .unwrap_or("forge-invalid-universal.jar");
        let jar = zip_with_entries(&[
            ("install_profile.json", install_bytes.as_slice()),
            (file_path, b"legacy root"),
        ]);
        let authenticated =
            plan_authenticated_installer(VerifiedLoaderSource::from_test_bytes(jar))?;
        bind_authenticated_installer_plan(authenticated, record)
    }

    fn zip_with_entry(name: &str, bytes: Vec<u8>) -> Vec<u8> {
        zip_with_entries(&[(name, bytes.as_slice())])
    }

    fn zip_with_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, bytes) in entries {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .expect("start zip file");
                writer.write_all(bytes).expect("write zip file");
            }
            writer.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    fn zip_with_generated_maven_entries(count: usize, bytes_per_entry: usize) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            writer
                .start_file("version.json", SimpleFileOptions::default())
                .expect("start version json");
            let libraries = (0..count)
                .map(|index| serde_json::json!({"name": format!("example:artifact-{index}:1.0")}))
                .collect::<Vec<_>>();
            writer
                .write_all(
                    serde_json::to_string(&serde_json::json!({
                        "id": "forge",
                        "libraries": libraries
                    }))
                    .expect("serialize version json")
                    .as_bytes(),
                )
                .expect("write version json");
            for index in 0..count {
                writer
                    .start_file(
                        format!("maven/example/artifact-{index}/1.0/artifact-{index}-1.0.jar"),
                        SimpleFileOptions::default(),
                    )
                    .expect("start Maven entry");
                writer
                    .write_all(&vec![b'x'; bytes_per_entry])
                    .expect("write Maven entry");
            }
            writer.finish().expect("finish generated installer");
        }
        cursor.into_inner()
    }

    fn zip_contains(bytes: &[u8], name: &str) -> bool {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip archive");
        archive.by_name(name).is_ok()
    }

    fn plan(bytes: &[u8]) -> AuthenticatedForgeInstallerPlan {
        plan_authenticated_installer(VerifiedLoaderSource::from_test_bytes(bytes.to_vec()))
            .expect("authenticated installer plan")
    }

    fn embedded_artifact<'a>(plan: &'a AuthenticatedForgeInstallerPlan, path: &str) -> &'a [u8] {
        plan.embedded_maven_artifacts()
            .iter()
            .find(|artifact| artifact.relative_path().as_str() == path)
            .expect("embedded Maven artifact")
            .bytes()
    }
}
