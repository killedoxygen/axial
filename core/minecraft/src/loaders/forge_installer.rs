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
    #[error("installer contains an undeclared embedded Maven artifact: {name}")]
    UndeclaredEmbeddedArtifact { name: String },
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
    #[error("Forge client processor does not declare authenticated outputs")]
    MissingForgeProcessorOutputs,
    #[error("Forge processor output declaration is invalid")]
    InvalidForgeProcessorOutput,
    #[error("multiple Forge processors declare the same output")]
    MultipleForgeProcessorProducers,
    #[error("Forge processor declarations contain a portable case-fold alias")]
    ForgeProcessorPortableAlias,
    #[error("Forge processor declarations contain a dependency cycle")]
    ForgeProcessorDependencyCycle,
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
            Self::UndeclaredEmbeddedArtifact { .. } => "undeclared_embedded_artifact",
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
            Self::MissingForgeProcessorOutputs => "missing_processor_outputs",
            Self::InvalidForgeProcessorOutput => "invalid_processor_output",
            Self::MultipleForgeProcessorProducers => "multiple_processor_producers",
            Self::ForgeProcessorPortableAlias => "processor_portable_alias",
            Self::ForgeProcessorDependencyCycle => "processor_dependency_cycle",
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
    processor_disposition: BoundProcessorDisposition,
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
    source: VerifiedLoaderSource,
    version: LoaderProfileFragment,
    library_declarations: InstallerDeclarationState,
    strip_client_meta: bool,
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
    pub(crate) fn into_network_install(
        self,
    ) -> Result<PendingForgeNetworkInstall, ForgeInstallerError> {
        let (execution, jobs) = match self {
            Self::Run(execution) => {
                let BoundForgeProcessorExecution { plan, continuation } = *execution;
                let (continuation, jobs) = continuation.into_network_install()?;
                (
                    Self::Run(Box::new(BoundForgeProcessorExecution {
                        plan,
                        continuation,
                    })),
                    jobs,
                )
            }
            Self::Continue(continuation) => {
                let (continuation, jobs) = continuation.into_network_install()?;
                (Self::Continue(Box::new(continuation)), jobs)
            }
        };
        Ok(PendingForgeNetworkInstall { execution, jobs })
    }

    pub(crate) fn into_reconstruction_sources(
        self,
    ) -> Result<PendingForgeReconstructionSources, ForgeInstallerError> {
        let (execution, jobs) = match self {
            Self::Run(execution) => {
                let BoundForgeProcessorExecution { plan, continuation } = *execution;
                let (continuation, jobs) = continuation.into_reconstruction_sources()?;
                (
                    Self::Run(Box::new(BoundForgeProcessorExecution {
                        plan,
                        continuation,
                    })),
                    jobs,
                )
            }
            Self::Continue(continuation) => {
                let (continuation, jobs) = continuation.into_reconstruction_sources()?;
                (Self::Continue(Box::new(continuation)), jobs)
            }
        };
        let required_execution_inputs = match &execution {
            Self::Run(execution) => execution
                .plan
                .input_artifacts
                .iter()
                .filter(|(_, contract)| {
                    matches!(contract.source, BoundProcessorInputSource::Download)
                })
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
        match self.execution {
            BoundForgeInstallExecution::Run(execution) => {
                let BoundForgeProcessorExecution { plan, continuation } = *execution;
                let continuation = continuation.complete_network(sources)?;
                Ok(BoundForgeInstallExecution::Run(Box::new(
                    BoundForgeProcessorExecution { plan, continuation },
                )))
            }
            BoundForgeInstallExecution::Continue(continuation) => {
                let continuation = continuation.complete_network(sources)?;
                Ok(BoundForgeInstallExecution::Continue(Box::new(continuation)))
            }
        }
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
        match self.execution {
            BoundForgeInstallExecution::Run(execution) => {
                let BoundForgeProcessorExecution { plan, continuation } = *execution;
                let continuation = continuation.complete_reconstruction_sources(streamed)?;
                Ok(BoundForgeInstallExecution::Run(Box::new(
                    BoundForgeProcessorExecution { plan, continuation },
                )))
            }
            BoundForgeInstallExecution::Continue(continuation) => {
                let continuation = continuation.complete_reconstruction_sources(streamed)?;
                Ok(BoundForgeInstallExecution::Continue(Box::new(continuation)))
            }
        }
    }
}

pub(crate) struct VerifiedInstallerReceiptSource {
    source: VerifiedLoaderSource,
    version: LoaderProfileFragment,
    strip_client_meta: bool,
}

pub(crate) struct AuthenticatedInstallerReceiptInput {
    source: VerifiedInstallerReceiptSource,
    libraries: SealedInstallerLibrarySources,
}

pub(crate) struct AuthenticatedInstallerReconstructionInput {
    source: VerifiedInstallerReceiptSource,
    library_declarations: SealedExactLibraryDeclarations,
}

pub(crate) struct VerifiedInstallerClientBytes {
    bytes: Vec<u8>,
    transformation: InstallerClientTransformation,
    base_size: u64,
    base_sha1: [u8; 20],
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum InstallerClientTransformation {
    ExactBase,
    StripSignedMetadata,
}

pub(crate) enum BoundProcessorDisposition {
    TypedRunnable(BoundProcessorPlan),
    LegacyNoClientWork,
    EmptyClientWork,
}

pub(crate) struct BoundProcessorPlan {
    pub(super) steps: Vec<BoundProcessorStep>,
    pub(super) data: BTreeMap<String, BoundProcessorData>,
    pub(super) installer_data: BTreeMap<PortableRelativePath, Vec<u8>>,
    pub(super) input_artifacts: BTreeMap<PortableRelativePath, BoundProcessorInputContract>,
}

pub(super) struct BoundProcessorStep {
    pub(super) action: BoundProcessorAction,
    pub(super) jar: BoundProcessorArtifact,
    pub(super) classpath: Vec<BoundProcessorArtifact>,
    pub(super) args: Vec<BoundProcessorArgument>,
    pub(super) outputs: Vec<BoundProcessorOutput>,
}

#[derive(Clone)]
pub(super) enum BoundProcessorAction {
    Java,
    ExtractMcpMappings { input: BoundProcessorArtifact },
    DownloadMojmaps,
    SplitJar,
}

pub(super) enum BoundProcessorArgument {
    Artifact(BoundProcessorArtifact),
    OutputArtifact(BoundProcessorArtifact),
    Template(Vec<BoundProcessorArgumentPart>),
}

pub(super) enum BoundProcessorArgumentPart {
    Literal(String),
    DataToken(String),
    OutputToken(String),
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

pub(super) struct BoundProcessorOutput {
    pub(super) artifact: BoundProcessorArtifact,
    pub(super) expectation: BoundProcessorOutputExpectation,
    pub(super) role: BoundProcessorOutputRole,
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

#[derive(Clone)]
pub(super) struct BoundProcessorInputContract {
    pub(super) sha1: [u8; 20],
    pub(super) size: Option<u64>,
    pub(super) source: BoundProcessorInputSource,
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

#[derive(Clone, Copy)]
pub(super) enum BoundProcessorOutputRole {
    Intermediate,
    Terminal { expected_size: Option<u64> },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AuthenticatedEmbeddedMavenArtifact {
    relative_path: PortableRelativePath,
    bytes: Vec<u8>,
}

pub(crate) struct AuthenticatedInstallerLibraryInputs {
    libraries: Vec<Library>,
    embedded_artifacts: Vec<AuthenticatedEmbeddedMavenArtifact>,
    terminal_outputs: Vec<(
        PortableRelativePath,
        BoundProcessorOutputExpectation,
        Option<u64>,
    )>,
}

pub(crate) struct AuthenticatedInstallerLibraryParts {
    pub(crate) libraries: Vec<Library>,
    pub(crate) embedded_artifacts: Vec<AuthenticatedEmbeddedMavenArtifact>,
    pub(crate) terminal_outputs: Vec<(
        PortableRelativePath,
        BoundProcessorOutputExpectation,
        Option<u64>,
    )>,
}

impl AuthenticatedInstallerLibraryInputs {
    pub(crate) fn into_parts(self) -> AuthenticatedInstallerLibraryParts {
        AuthenticatedInstallerLibraryParts {
            libraries: self.libraries,
            embedded_artifacts: self.embedded_artifacts,
            terminal_outputs: self.terminal_outputs,
        }
    }

    #[cfg(test)]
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

    #[cfg(test)]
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
    pub(crate) fn processor_disposition(&self) -> &BoundProcessorDisposition {
        &self.processor_disposition
    }

    pub(crate) fn into_install_execution(
        self,
    ) -> Result<BoundForgeInstallExecution, ForgeInstallerError> {
        let Self {
            authenticated,
            processor_disposition,
        } = self;
        let terminal_outputs = match &processor_disposition {
            BoundProcessorDisposition::TypedRunnable(plan) => plan
                .steps
                .iter()
                .flat_map(|step| &step.outputs)
                .filter_map(|output| match output.role {
                    BoundProcessorOutputRole::Intermediate => None,
                    BoundProcessorOutputRole::Terminal { expected_size } => Some((
                        output.artifact.relative_path.clone(),
                        output.expectation.clone(),
                        expected_size,
                    )),
                })
                .collect(),
            BoundProcessorDisposition::LegacyNoClientWork
            | BoundProcessorDisposition::EmptyClientWork => Vec::new(),
        };
        let AuthenticatedForgeInstallerPlan {
            source,
            version,
            install_profile_json: _,
            libraries,
            embedded_maven_artifacts,
            strip_client_meta,
        } = authenticated;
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
            source,
            version,
            library_declarations: InstallerDeclarationState::Bound(library_declarations),
            strip_client_meta,
        };
        Ok(match processor_disposition {
            BoundProcessorDisposition::TypedRunnable(plan) => {
                BoundForgeInstallExecution::Run(Box::new(BoundForgeProcessorExecution {
                    plan,
                    continuation,
                }))
            }
            BoundProcessorDisposition::LegacyNoClientWork
            | BoundProcessorDisposition::EmptyClientWork => {
                BoundForgeInstallExecution::Continue(Box::new(continuation))
            }
        })
    }
}

impl BoundForgeProcessorExecution {
    fn has_exact_terminal_declarations(&self) -> bool {
        let mut saw_terminal = false;
        for output in self.plan.steps.iter().flat_map(|step| &step.outputs) {
            if matches!(output.role, BoundProcessorOutputRole::Terminal { .. })
                && matches!(
                    output.expectation,
                    BoundProcessorOutputExpectation::Derived(_)
                )
            {
                return false;
            }
            match output.role {
                BoundProcessorOutputRole::Intermediate => {}
                BoundProcessorOutputRole::Terminal {
                    expected_size: Some(_),
                } => saw_terminal = true,
                BoundProcessorOutputRole::Terminal {
                    expected_size: None,
                } => return false,
            }
        }
        saw_terminal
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
        self.source.bytes()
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
        self.version.inherits_from == minecraft_version
            && self.source.matches_logical_identity(target_version_id)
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
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::TerminalPending(library_declarations) = library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let sealed = match outputs {
            Some(outputs) => library_declarations.seal_terminal_outputs(outputs),
            None => library_declarations.seal_without_terminal_outputs(),
        };
        let libraries =
            sealed.map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?;
        Ok(AuthenticatedInstallerReceiptInput {
            source: VerifiedInstallerReceiptSource {
                source,
                version,
                strip_client_meta,
            },
            libraries,
        })
    }

    pub(crate) fn into_reconstruction_receipt_input(
        self,
    ) -> Result<AuthenticatedInstallerReconstructionInput, ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::ReconstructionTerminal(library_declarations) =
            library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let library_declarations = library_declarations
            .seal_declared_terminal_outputs()
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?;
        Ok(AuthenticatedInstallerReconstructionInput {
            source: VerifiedInstallerReceiptSource {
                source,
                version,
                strip_client_meta,
            },
            library_declarations,
        })
    }

    pub(crate) fn into_observed_reconstruction_receipt_input(
        self,
        outputs: crate::loaders::VerifiedProcessorOutputs,
    ) -> Result<AuthenticatedInstallerReconstructionInput, ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::ReconstructionTerminal(library_declarations) =
            library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let library_declarations = library_declarations
            .seal_observed_terminal_outputs(outputs)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?;
        Ok(AuthenticatedInstallerReconstructionInput {
            source: VerifiedInstallerReceiptSource {
                source,
                version,
                strip_client_meta,
            },
            library_declarations,
        })
    }

    fn into_network_install(
        self,
    ) -> Result<(Self, Vec<ClassifiedLibraryDownload>), ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::Bound(library_declarations) = library_declarations else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let (library_declarations, jobs) = library_declarations
            .into_network_jobs()
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok((
            Self {
                source,
                version,
                library_declarations: InstallerDeclarationState::NetworkPending(
                    library_declarations,
                ),
                strip_client_meta,
            },
            jobs,
        ))
    }

    fn into_reconstruction_sources(
        self,
    ) -> Result<(Self, Vec<ClassifiedLibraryReconstruction>), ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::Bound(library_declarations) = library_declarations else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let (library_declarations, jobs) = library_declarations.into_reconstruction_jobs();
        Ok((
            Self {
                source,
                version,
                library_declarations: InstallerDeclarationState::ReconstructionPending(
                    library_declarations,
                ),
                strip_client_meta,
            },
            jobs,
        ))
    }

    fn complete_network(
        self,
        sources: Vec<crate::download::library_source::RetainedLibraryComponentSource>,
    ) -> Result<Self, ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::NetworkPending(library_declarations) = library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let library_declarations = library_declarations
            .complete_network(sources)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok(Self {
            source,
            version,
            library_declarations: InstallerDeclarationState::TerminalPending(library_declarations),
            strip_client_meta,
        })
    }

    fn complete_reconstruction_sources(
        self,
        streamed: Vec<crate::download::ExactLibraryDownloadProof>,
    ) -> Result<Self, ForgeInstallerError> {
        let Self {
            source,
            version,
            library_declarations,
            strip_client_meta,
        } = self;
        let InstallerDeclarationState::ReconstructionPending(library_declarations) =
            library_declarations
        else {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        };
        let library_declarations = library_declarations
            .complete_network(streamed)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
        Ok(Self {
            source,
            version,
            library_declarations: InstallerDeclarationState::ReconstructionTerminal(
                library_declarations,
            ),
            strip_client_meta,
        })
    }
}

impl AuthenticatedInstallerReceiptInput {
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

    pub(crate) fn into_parts(
        self,
    ) -> (
        VerifiedInstallerReceiptSource,
        SealedInstallerLibrarySources,
    ) {
        (self.source, self.libraries)
    }
}

impl AuthenticatedInstallerReconstructionInput {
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

    pub(crate) fn into_parts(
        self,
    ) -> (
        VerifiedInstallerReceiptSource,
        SealedExactLibraryDeclarations,
    ) {
        (self.source, self.library_declarations)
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
        let (bytes, transformation) = if self.strip_client_meta {
            (
                strip_signed_metadata_in_memory(authenticated_base_bytes, "Minecraft client")?,
                InstallerClientTransformation::StripSignedMetadata,
            )
        } else {
            (
                authenticated_base_bytes.to_vec(),
                InstallerClientTransformation::ExactBase,
            )
        };
        Ok(VerifiedInstallerClientBytes {
            bytes,
            transformation,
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
            && self.transformation
                == if source.strip_client_meta {
                    InstallerClientTransformation::StripSignedMetadata
                } else {
                    InstallerClientTransformation::ExactBase
                }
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
    let mut allowed = declared_embedded_maven_paths(&libraries, install_info.as_ref())?;
    let legacy_profile = install_profile_json
        .as_deref()
        .and_then(|profile| serde_json::from_slice::<LegacyInstallProfile>(profile).ok());
    let legacy_path = legacy_profile
        .as_ref()
        .map(legacy_root_artifact_path)
        .transpose()?;
    if let Some(path) = legacy_path.as_ref() {
        insert_portable_path(&mut allowed, path)?;
    }

    let mut embedded = BTreeMap::new();
    let mut embedded_total = 0_u64;
    for (index, path, source_name) in embedded_candidates {
        if !allowed.contains_key(&portable_path_key(&path)) {
            return Err(ForgeInstallerError::UndeclaredEmbeddedArtifact { name: source_name });
        }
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
    let processor_disposition = if legacy_profile.is_some() {
        BoundProcessorDisposition::LegacyNoClientWork
    } else {
        let profile = install_profile
            .as_ref()
            .ok_or(ForgeInstallerError::IdentityMismatch)?;
        validate_processor_disposition_bounds(profile)?;
        let mut has_client_work = false;
        for processor in &profile.processors {
            has_client_work |= validate_processor_sides(&processor.sides)?;
        }
        if !has_client_work {
            BoundProcessorDisposition::EmptyClientWork
        } else {
            BoundProcessorDisposition::TypedRunnable(bind_forge_processor_plan(
                authenticated.source.bytes(),
                record,
                &authenticated.version,
                profile,
                &mut authenticated.libraries,
                &authenticated.embedded_maven_artifacts,
            )?)
        }
    };

    Ok(BoundForgeInstallerPlan {
        authenticated,
        processor_disposition,
    })
}

impl BoundProcessorPlan {
    fn is_structurally_complete(&self) -> bool {
        self.steps.iter().all(|step| {
            processor_artifact_is_valid(&step.jar)
                && step.classpath.iter().all(processor_artifact_is_valid)
                && step.args.iter().all(|arg| match arg {
                    BoundProcessorArgument::Artifact(artifact)
                    | BoundProcessorArgument::OutputArtifact(artifact) => {
                        processor_artifact_is_valid(artifact)
                    }
                    BoundProcessorArgument::Template(parts) => {
                        !parts.is_empty()
                            && parts.iter().all(|part| match part {
                                BoundProcessorArgumentPart::Literal(value) => !value.is_empty(),
                                BoundProcessorArgumentPart::DataToken(token) => {
                                    self.data.contains_key(token)
                                }
                                BoundProcessorArgumentPart::OutputToken(token) => {
                                    self.data.contains_key(token)
                                }
                                BoundProcessorArgumentPart::BuiltinToken(token) => matches!(
                                    token,
                                    ProcessorBuiltinToken::MinecraftJar
                                        | ProcessorBuiltinToken::Side
                                        | ProcessorBuiltinToken::MinecraftVersion
                                        | ProcessorBuiltinToken::Root
                                        | ProcessorBuiltinToken::LibraryDir
                                        | ProcessorBuiltinToken::Installer
                                ),
                            })
                    }
                })
                && !step.outputs.is_empty()
                && step.outputs.iter().all(|output| {
                    processor_artifact_is_valid(&output.artifact)
                        && match output.role {
                            BoundProcessorOutputRole::Intermediate => true,
                            BoundProcessorOutputRole::Terminal { expected_size } => {
                                expected_size.is_none_or(|size| size > 0)
                            }
                        }
                })
        }) && self.data.iter().all(|(key, value)| {
            valid_processor_token(key)
                && match value {
                    BoundProcessorData::Artifact(artifact) => processor_artifact_is_valid(artifact),
                    BoundProcessorData::InstallerData(path) => {
                        self.installer_data.contains_key(path)
                    }
                    BoundProcessorData::Literal(value) => !value.is_empty(),
                }
        }) && self.installer_data.iter().all(|(path, bytes)| {
            !path.as_str().is_empty() && bytes.len() as u64 <= MAX_FORGE_PROCESSOR_DATA_ENTRY_BYTES
        }) && self.input_artifacts.iter().all(|(path, contract)| {
            !path.as_str().is_empty()
                && contract.size.is_none_or(|size| size > 0)
                && matches!(
                    contract.source,
                    BoundProcessorInputSource::Download | BoundProcessorInputSource::Embedded
                )
        })
    }
}

fn processor_artifact_is_valid(artifact: &BoundProcessorArtifact) -> bool {
    !artifact.coordinate.is_empty() && !artifact.relative_path.as_str().is_empty()
}

struct ForgeRecipeStep {
    action: BoundProcessorAction,
    outputs: Vec<(BoundProcessorArtifact, BoundProcessorOutputExpectation)>,
}

struct ForgeRecipe {
    /// One per client processor. There is no work in one that makes only a folder or a file that nothing reads.
    steps: Vec<Option<ForgeRecipeStep>>,
    /// Generated files that the loader reads when it starts.
    runtime: BTreeSet<String>,
}

enum ClientAction {
    ExtractMappings,
    DownloadMojmaps,
    SplitJar,
    Java,
    MakeFolder,
}

/// A step of the official installers: its tool, its exact arguments and the files it makes. `$VERSION` is the release
/// and `$MAPPINGS` the published archive that names the release's parameters and members.
struct ClientStep(
    ClientAction,
    &'static str,
    &'static str,
    &'static [&'static str],
);

#[rustfmt::skip]
const CLIENT_STEPS: &[ClientStep] = &[
    ClientStep(ClientAction::ExtractMappings, "installertools",
        "--task MCP_DATA --input $MAPPINGS --output {MAPPINGS} --key mappings", &["MAPPINGS"]),
    ClientStep(ClientAction::MakeFolder, "installertools", "--task CREATE_PARENTS --target {MC_SRG}", &[]),
    ClientStep(ClientAction::DownloadMojmaps, "installertools",
        "--task DOWNLOAD_MOJMAPS --version $VERSION --side {SIDE} --output {MOJMAPS}", &["MOJMAPS"]),
    // The next tool reads the published form as well, and its own result has a digest.
    ClientStep(ClientAction::DownloadMojmaps, "installertools",
        "--task DOWNLOAD_MOJMAPS --sanitize --version $VERSION --side {SIDE} --output {MOJMAPS}", &["MOJMAPS"]),
    ClientStep(ClientAction::Java, "installertools",
        "--task MERGE_MAPPING --left {MAPPINGS} --right {MOJMAPS} --output {MERGED_MAPPINGS} --classes --reverse-right",
        &["MERGED_MAPPINGS"]),
    ClientStep(ClientAction::Java, "installertools",
        "--task MERGE_MAPPING --left {MAPPINGS} --right {MOJMAPS} --output {MERGED_MAPPINGS} --classes --fields --methods --reverse-right",
        &["MERGED_MAPPINGS"]),
    ClientStep(ClientAction::Java, "installertools",
        "--task MERGE_MAPPING --merge {MAPPINGS} --base {MOJMAPS} --output {MERGED_MAPPINGS} --reverse-base",
        &["MERGED_MAPPINGS"]),
    ClientStep(ClientAction::SplitJar, "jarsplitter",
        "--input {MINECRAFT_JAR} --slim {MC_SLIM} --extra {MC_EXTRA} --srg {MAPPINGS}", &["MC_SLIM", "MC_EXTRA"]),
    ClientStep(ClientAction::SplitJar, "jarsplitter",
        "--input {MINECRAFT_JAR} --slim {MC_SLIM} --extra {MC_EXTRA} --srg {MERGED_MAPPINGS}", &["MC_SLIM", "MC_EXTRA"]),
    ClientStep(ClientAction::Java, "SpecialSource",
        "--in-jar {MC_SLIM} --out-jar {MC_SRG} --srg-in {MAPPINGS}", &["MC_SRG"]),
    ClientStep(ClientAction::Java, "vignette",
        "--jar-in {MC_SLIM} --jar-out {MC_SRG} --mapping-format tsrg2 --mappings {MERGED_MAPPINGS} --create-inits --fix-param-annotations --fernflower-meta",
        &["MC_SRG"]),
    ClientStep(ClientAction::Java, "AutoRenamingTool",
        "--input {MC_SLIM} --output {MC_SRG} --names {MERGED_MAPPINGS} --ann-fix --ids-fix --src-fix --record-fix", &["MC_SRG"]),
    ClientStep(ClientAction::Java, "AutoRenamingTool",
        "--input {MINECRAFT_JAR} --output {MC_SRG} --names {MERGED_MAPPINGS} --ann-fix --ids-fix --src-fix --record-fix --strip-sigs",
        &["MC_SRG"]),
    ClientStep(ClientAction::Java, "AutoRenamingTool",
        "--input {MINECRAFT_JAR} --output {MC_OFF} --names {MOJMAPS} --ann-fix --ids-fix --src-fix --record-fix --strip-sigs --reverse",
        &["MC_OFF"]),
    ClientStep(ClientAction::Java, "binarypatcher", "--clean {MC_SRG} --output {PATCHED} --apply {BINPATCH}", &["PATCHED"]),
    ClientStep(ClientAction::Java, "binarypatcher",
        "--clean {MC_SRG} --output {PATCHED} --apply {BINPATCH} --data --unpatched", &["PATCHED"]),
    ClientStep(ClientAction::Java, "binarypatcher",
        "--clean {MC_OFF} --output {PATCHED} --apply {BINPATCH} --data --unpatched", &["PATCHED"]),
    ClientStep(ClientAction::Java, "installertools",
        "--task PROCESS_MINECRAFT_JAR --input {MINECRAFT_JAR} --input-mappings {MOJMAPS} --output {PATCHED} --extract-libraries-to {ROOT}/libraries/ --neoform-data $MAPPINGS --apply-patches {BINPATCH}",
        &["PATCHED"]),
    ClientStep(ClientAction::Java, "installertools",
        "--task PROCESS_MINECRAFT_JAR --no-mod-manifest --input {MINECRAFT_JAR} --output {PATCHED} --extract-libraries-to {ROOT}/libraries/ --apply-patches {BINPATCH}",
        &["PATCHED"]),
];

/// The identities that the files and arguments of one installer share.
struct ClientIdentity<'a> {
    minecraft: &'a str,
    loader: &'a str,
    neoforge: bool,
    /// The release and the revision of its published mappings. Later loaders need none.
    mappings: Option<String>,
}

impl ClientIdentity<'_> {
    fn mappings_root(&self) -> &'static str {
        if self.neoforge {
            "net.neoforged:neoform"
        } else {
            "de.oceanlabs.mcp:mcp_config"
        }
    }

    fn published_mappings(&self, arg: &str) -> Option<String> {
        let version = exact_delimited(arg, '[', ']')?
            .strip_prefix(self.mappings_root())?
            .strip_prefix(':')?;
        let version = version
            .strip_suffix("@zip")
            .or_else(|| version.strip_suffix(":mappings@tsrg.lzma"))?;
        self.revision(version)?;
        Some(version.to_owned())
    }

    fn revision<'v>(&self, version: &'v str) -> Option<&'v str> {
        version
            .strip_prefix(self.minecraft)?
            .strip_prefix('-')
            .filter(|revision| !revision.is_empty() && !revision.contains(':'))
    }

    /// Later installers share files of the release itself between builds of the loader.
    fn names(&self, token: &str, coordinate: &str) -> bool {
        let mappings = self.mappings.as_deref();
        let release = |classifier: &str| {
            std::iter::once(self.minecraft)
                .chain(mappings)
                .any(|version| coordinate == format!("net.minecraft:client:{version}:{classifier}"))
        };
        let text = |classifier: &str| {
            ["txt", "tsrg"].into_iter().any(|extension| {
                mappings.is_some_and(|version| {
                    coordinate
                        == format!(
                            "{}:{version}:{classifier}@{extension}",
                            self.mappings_root()
                        )
                })
            })
        };
        match token {
            "MAPPINGS" => text("mappings"),
            "MERGED_MAPPINGS" => text("mappings-merged"),
            "MOJMAPS" => release("mappings@txt") || release("mappings@tsrg"),
            "MC_SLIM" => release("slim") || release("slim-stable"),
            "MC_EXTRA" => release("extra") || release("extra-stable"),
            "MC_SRG" => release("srg"),
            "MC_OFF" => release("official"),
            "PATCHED" if self.neoforge => {
                coordinate == format!("net.neoforged:neoforge:{}:client", self.loader)
                    || coordinate
                        == format!("net.neoforged:minecraft-client-patched:{}", self.loader)
            }
            "PATCHED" => {
                coordinate
                    == format!(
                        "net.minecraftforge:forge:{}-{}:client",
                        self.minecraft, self.loader
                    )
            }
            _ => false,
        }
    }

    /// The installed profile starts this loader and no other.
    fn validate_arguments(
        &self,
        version: &LoaderProfileFragment,
        spec: Option<i32>,
        libraries: &[Library],
    ) -> Result<(), ForgeInstallerError> {
        let arguments = version
            .arguments
            .as_ref()
            .filter(|arguments| arguments.game.iter().all(|arg| arg.rules.is_empty()))
            .ok_or(ForgeInstallerError::InvalidForgeProcessor)?;
        let revision = self
            .mappings
            .as_deref()
            .and_then(|version| self.revision(version));
        let mut fml = libraries.iter().filter_map(|library| {
            library
                .name
                .strip_prefix("net.neoforged.fancymodloader:loader:")
                .map(|version| version.strip_suffix("@jar").unwrap_or(version))
        });
        let fml = fml.next().filter(|version| {
            !version.is_empty() && !version.contains([':', '@']) && fml.next().is_none()
        });
        let identities = if self.neoforge {
            [
                ("--fml.neoForgeVersion", Some(self.loader)),
                ("--fml.mcVersion", Some(self.minecraft)),
                ("--fml.neoFormVersion", revision),
                ("--fml.fmlVersion", fml),
            ]
        } else {
            [
                ("--fml.forgeVersion", Some(self.loader)),
                ("--fml.mcVersion", Some(self.minecraft)),
                ("--fml.mcpVersion", revision),
                ("--fml.forgeGroup", Some("net.minecraftforge")),
            ]
        };
        // The newest loaders read their identity from their own archives.
        let expected = match (self.neoforge, version.main_class.as_str()) {
            (false, "cpw.mods.modlauncher.Launcher") if spec == Some(0) => 4,
            (false, "cpw.mods.bootstraplauncher.BootstrapLauncher") if spec == Some(1) => 4,
            (false, "net.minecraftforge.bootstrap.BootstrapLauncher") if spec == Some(1) => 4,
            (false, "net.minecraftforge.bootstrap.ForgeBootstrap") if spec == Some(1) => 0,
            (true, "cpw.mods.bootstraplauncher.BootstrapLauncher") => 4,
            (true, "net.neoforged.fml.startup.Client") => 3,
            _ => return Err(ForgeInstallerError::InvalidForgeProcessor),
        };
        let mut found = HashSet::new();
        let mut args = arguments.game.iter().flat_map(|arg| arg.value.iter());
        while let Some(arg) = args.next() {
            let known = match arg.as_str() {
                "--launchTarget" => args.next().is_some_and(|target| {
                    matches!(
                        target.as_str(),
                        "fmlclient" | "forgeclient" | "forge_client" | "neoforgeclient"
                    )
                }),
                flag if flag.starts_with("--fml.") => {
                    let value = args.next().map(String::as_str);
                    let own = |(name, identity): &(&str, Option<&str>)| {
                        *name == flag && identity.is_some() && *identity == value
                    };
                    identities.iter().any(own) && found.insert(flag)
                }
                _ => true,
            };
            if !known {
                return Err(ForgeInstallerError::InvalidForgeProcessor);
            }
        }
        if found.len() != expected {
            return Err(ForgeInstallerError::InvalidForgeProcessor);
        }
        Ok(())
    }
}

/// Reads what each client step of an official installer makes. Older installers declare few of their files.
fn bind_client_recipe(
    record: &LoaderBuildRecord,
    version: &LoaderProfileFragment,
    profile: &InstallProfileDeclarations,
    data: &BTreeMap<String, BoundProcessorData>,
    libraries: &mut Vec<Library>,
) -> Result<ForgeRecipe, ForgeInstallerError> {
    let neoforge = match (record.component_id, record.strategy) {
        (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern) => false,
        (LoaderComponentId::NeoForge, LoaderInstallStrategy::NeoForgeModern) => true,
        _ => return Err(ForgeInstallerError::InvalidForgeProcessor),
    };
    let mut client = Vec::new();
    for processor in &profile.processors {
        if validate_processor_sides(&processor.sides)? {
            client.push(processor);
        }
    }
    let mut identity = ClientIdentity {
        minecraft: &record.minecraft_version,
        loader: &record.loader_version,
        neoforge,
        mappings: None,
    };
    let published: BTreeSet<_> = client
        .iter()
        .flat_map(|processor| &processor.args)
        .filter_map(|arg| identity.published_mappings(arg))
        .collect();
    let declared = match data.get("MCP_VERSION") {
        Some(BoundProcessorData::Literal(revision)) if neoforge => Some(revision.clone()),
        Some(BoundProcessorData::Literal(revision)) => {
            Some(format!("{}-{revision}", record.minecraft_version))
        }
        Some(_) => return Err(ForgeInstallerError::InvalidForgeProcessorData),
        None => None,
    };
    identity.mappings = published.first().cloned().or_else(|| declared.clone());
    if published.len() > 1
        || declared.is_some_and(|declared| {
            identity.revision(&declared).is_none() || Some(&declared) != identity.mappings.as_ref()
        })
    {
        return Err(ForgeInstallerError::InvalidForgeProcessorData);
    }
    identity.validate_arguments(version, profile.spec, libraries)?;
    if !matches!(data.get("BINPATCH"), Some(BoundProcessorData::InstallerData(path))
        if path.as_str() == "data/client.lzma")
    {
        return Err(ForgeInstallerError::InvalidForgeProcessorData);
    }

    let matches = |step: &ClientStep, processor: &ProcessorDeclaration| {
        let mut parts = processor.jar.split(':');
        let vendor = matches!(
            parts.next(),
            Some(
                "net.minecraftforge"
                    | "net.minecraftforge.lex"
                    | "net.md-5"
                    | "net.neoforged"
                    | "net.neoforged.installertools"
            )
        );
        let tool = parts.next().unwrap_or_default();
        let bundle = matches!(parts.nth(1), None | Some("all" | "fatjar"));
        vendor
            && bundle
            && parts.next().is_none()
            && tool.strip_prefix("Forge").unwrap_or(tool) == step.1
            && step.2.split(' ').count() == processor.args.len()
            && step
                .2
                .split(' ')
                .zip(&processor.args)
                .all(|(expected, arg)| match expected {
                    "$VERSION" => *arg == record.minecraft_version,
                    "$MAPPINGS" => identity.published_mappings(arg).is_some(),
                    _ => arg == expected,
                })
    };
    let derivation = ProcessorDerivation(Arc::new(()));
    let splits = client.iter().any(|processor| {
        CLIENT_STEPS
            .iter()
            .any(|step| step.3.contains(&"MC_EXTRA") && matches(step, processor))
    });
    let mut runtime = BTreeSet::new();
    let mut steps = Vec::with_capacity(client.len());
    let mut repeatable = true;
    for processor in &client {
        let step = CLIENT_STEPS
            .iter()
            .find(|step| matches(step, processor))
            .ok_or(ForgeInstallerError::InvalidForgeProcessor)?;
        let unread = step.3 == ["MAPPINGS"]
            && !client.iter().any(|reader| {
                !std::ptr::eq(*reader, *processor)
                    && reader.args.iter().any(|arg| arg == "{MAPPINGS}")
            });
        if unread {
            steps.push(None);
            continue;
        }
        let mut authored = BTreeMap::new();
        for (target, digest) in &processor.outputs {
            let artifact = resolve_processor_output_artifact(target, data)?;
            let sha1 = resolve_processor_output_sha1(digest, data)?;
            if authored.insert(artifact.relative_path, sha1).is_some() {
                return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
            }
        }
        if !authored.is_empty() && authored.len() != step.3.len() {
            return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
        }
        let declares = !authored.is_empty();
        let mut outputs = Vec::with_capacity(step.3.len());
        for token in step.3 {
            let artifact = resolve_processor_output_artifact(&format!("{{{token}}}"), data)?;
            if !identity.names(token, &artifact.coordinate) {
                return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
            }
            // Vignette writes classes in any order. The published digest of what is made from them is then of one run.
            repeatable &= step.1 != "vignette";
            let digest = format!("{token}_SHA");
            let mut sha1 = (repeatable && data.contains_key(&digest))
                .then(|| resolve_processor_output_sha1(&format!("{{{digest}}}"), data))
                .transpose()?;
            if declares {
                let own = authored
                    .remove(&artifact.relative_path)
                    .ok_or(ForgeInstallerError::InvalidForgeProcessorOutput)?;
                if sha1.is_some_and(|expected| expected != own) {
                    return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
                }
                sha1 = Some(own);
            }
            if processor.args.iter().any(|arg| arg == "--sanitize") {
                sha1 = None;
            }
            // A loader that splits the game reads all of its parts.
            if *token == "PATCHED" || splits && matches!(*token, "MC_SRG" | "MC_EXTRA") {
                sha1 = bind_generated_runtime_library(libraries, &artifact, sha1)?;
                runtime.insert(artifact.coordinate.clone());
            }
            let expectation = sha1
                .map(BoundProcessorOutputExpectation::ProviderSha1)
                .unwrap_or_else(|| BoundProcessorOutputExpectation::Derived(derivation.clone()));
            outputs.push((artifact, expectation));
        }
        let action = match step.0 {
            ClientAction::MakeFolder => {
                steps.push(None);
                continue;
            }
            ClientAction::ExtractMappings => {
                let version = identity.mappings.as_deref();
                let version = version.ok_or(ForgeInstallerError::InvalidForgeProcessorData)?;
                let input = format!("{}:{version}@zip", identity.mappings_root());
                BoundProcessorAction::ExtractMcpMappings {
                    input: parse_processor_artifact(&input)?,
                }
            }
            ClientAction::DownloadMojmaps => BoundProcessorAction::DownloadMojmaps,
            ClientAction::SplitJar => BoundProcessorAction::SplitJar,
            ClientAction::Java => BoundProcessorAction::Java,
        };
        steps.push(Some(ForgeRecipeStep { action, outputs }));
    }
    let parts = if splits { 3 } else { 1 };
    if runtime.len() != parts {
        return Err(ForgeInstallerError::MissingForgeProcessorOutputs);
    }
    Ok(ForgeRecipe { steps, runtime })
}

fn bind_generated_runtime_library(
    libraries: &mut Vec<Library>,
    artifact: &BoundProcessorArtifact,
    mut sha1: Option<[u8; 20]>,
) -> Result<Option<[u8; 20]>, ForgeInstallerError> {
    if let Some(library) = libraries
        .iter()
        .find(|library| library.name == artifact.coordinate)
    {
        let plans =
            library_artifact_plans_for(std::slice::from_ref(library), &default_environment())
                .map_err(|_| ForgeInstallerError::InvalidForgeProcessorFinalOutput)?;
        if plans.len() != 1
            || plans[0].relative_path != artifact.relative_path
            || plans[0].is_native
        {
            return Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput);
        }
        if let Some(declared) = plans[0].expected.sha1.as_deref() {
            let declared = decode_sha1(declared)
                .ok_or(ForgeInstallerError::InvalidForgeProcessorFinalOutput)?;
            if sha1.is_some_and(|expected| expected != declared) {
                return Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput);
            }
            sha1 = Some(declared);
        }
    } else {
        libraries.push(Library {
            name: artifact.coordinate.clone(),
            downloads: Some(LibraryDownload {
                artifact: Some(LibraryArtifact {
                    path: artifact.relative_path.as_str().to_string(),
                    sha1: sha1.map(hex::encode).unwrap_or_default(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    Ok(sha1)
}

fn bind_forge_processor_plan(
    installer: &[u8],
    record: &LoaderBuildRecord,
    version: &LoaderProfileFragment,
    profile: &InstallProfileDeclarations,
    libraries: &mut Vec<Library>,
    embedded: &[AuthenticatedEmbeddedMavenArtifact],
) -> Result<BoundProcessorPlan, ForgeInstallerError> {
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
    validate_processor_declaration_bounds(profile)?;
    validate_processor_data_keys(&profile.data)?;
    let mut referenced_data = referenced_client_processor_data(profile)?;
    let recipe_candidate = matches!(
        (record.component_id, record.strategy),
        (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern)
            | (
                LoaderComponentId::NeoForge,
                LoaderInstallStrategy::NeoForgeModern
            )
    ) && profile.processors.iter().any(|processor| {
        (processor.sides.is_empty() || processor.sides.iter().any(|side| side == "client"))
            && (processor.outputs.is_empty()
                || processor.args.iter().any(|arg| arg == "DOWNLOAD_MOJMAPS"))
    });
    if recipe_candidate {
        let digests: Vec<_> = referenced_data
            .iter()
            .map(|key| format!("{key}_SHA"))
            .chain(["MCP_VERSION".to_owned()])
            .filter(|key| profile.data.contains_key(key))
            .collect();
        referenced_data.extend(digests);
    }
    let data = referenced_data
        .into_iter()
        .map(|key| {
            let declaration = profile
                .data
                .get(&key)
                .ok_or(ForgeInstallerError::InvalidForgeProcessorData)?;
            parse_processor_data(&declaration.client).map(|value| (key, value))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let recipe = if recipe_candidate {
        Some(bind_client_recipe(
            record, version, profile, &data, libraries,
        )?)
    } else {
        None
    };
    let artifact_contracts = resolved_processor_artifact_contracts(libraries, embedded)?;
    let requested_data = data
        .values()
        .filter_map(|value| match value {
            BoundProcessorData::InstallerData(path) => Some(path.clone()),
            BoundProcessorData::Artifact(_) | BoundProcessorData::Literal(_) => None,
        })
        .collect::<BTreeSet<_>>();
    let installer_data = extract_authenticated_processor_data(installer, &requested_data)?;

    let mut steps = Vec::new();
    let mut producers = HashMap::<PortablePathKey, (String, usize)>::new();
    let mut dependencies = Vec::<BTreeMap<PortablePathKey, String>>::new();
    let mut recipe_steps = recipe.iter().flat_map(|recipe| &recipe.steps);
    for declaration in &profile.processors {
        let is_client = validate_processor_sides(&declaration.sides)?;
        if !is_client {
            continue;
        }
        let recipe_step = match recipe_steps.next() {
            Some(None) => continue,
            Some(Some(step)) => Some(step),
            None => None,
        };
        if declaration.outputs.is_empty() && recipe_step.is_none() {
            return Err(ForgeInstallerError::MissingForgeProcessorOutputs);
        }

        let jar = parse_processor_artifact(&declaration.jar)?;
        let classpath = declaration
            .classpath
            .iter()
            .map(|coordinate| parse_processor_artifact(coordinate))
            .collect::<Result<Vec<_>, _>>()?;
        let step_index = steps.len();
        let declared_outputs = match recipe_step {
            Some(step) => step.outputs.clone(),
            None => declaration
                .outputs
                .iter()
                .map(|(target, sha1)| {
                    Ok((
                        resolve_processor_output_artifact(target, &data)?,
                        BoundProcessorOutputExpectation::ProviderSha1(
                            resolve_processor_output_sha1(sha1, &data)?,
                        ),
                    ))
                })
                .collect::<Result<Vec<_>, ForgeInstallerError>>()?,
        };
        let mut outputs = Vec::with_capacity(declared_outputs.len());
        let mut current_outputs = BTreeMap::new();
        for (artifact, expectation) in declared_outputs {
            let portable = portable_path_key(&artifact.relative_path);
            let output = BoundProcessorOutput {
                artifact,
                expectation,
                role: BoundProcessorOutputRole::Intermediate,
            };
            match producers.get(&portable) {
                Some((existing, _)) if existing == output.artifact.relative_path.as_str() => {
                    return Err(ForgeInstallerError::MultipleForgeProcessorProducers);
                }
                Some(_) => return Err(ForgeInstallerError::ForgeProcessorPortableAlias),
                None => {
                    producers.insert(
                        portable.clone(),
                        (
                            output.artifact.relative_path.as_str().to_string(),
                            step_index,
                        ),
                    );
                }
            }
            current_outputs.insert(portable, output.artifact.relative_path.as_str().to_string());
            outputs.push(output);
        }

        let mut consumed = BTreeMap::new();
        record_processor_dependency(&mut consumed, &jar)?;
        for artifact in &classpath {
            record_processor_dependency(&mut consumed, artifact)?;
        }
        let args = declaration
            .args
            .iter()
            .map(|arg| parse_processor_argument(arg, &data, &current_outputs, &mut consumed))
            .collect::<Result<Vec<_>, _>>()?;
        dependencies.push(consumed);
        steps.push(BoundProcessorStep {
            action: match recipe_step {
                Some(step) => step.action.clone(),
                None => BoundProcessorAction::Java,
            },
            jar,
            classpath,
            args,
            outputs,
        });
    }

    let (input_artifacts, consumed_outputs) = bind_processor_dependency_contracts(
        &dependencies,
        &producers,
        &artifact_contracts.external_inputs,
    )?;
    classify_processor_outputs(
        &mut steps,
        &consumed_outputs,
        &artifact_contracts.final_inventory,
    )?;
    if let Some(recipe) = &recipe
        && steps.iter().flat_map(|step| &step.outputs).any(|output| {
            recipe.runtime.contains(&output.artifact.coordinate)
                != matches!(output.role, BoundProcessorOutputRole::Terminal { .. })
        })
    {
        return Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput);
    }
    let plan = BoundProcessorPlan {
        steps,
        data,
        installer_data,
        input_artifacts,
    };
    if !plan.is_structurally_complete() {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    Ok(plan)
}

fn validate_processor_disposition_bounds(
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
    validate_processor_declaration_bounds(profile)
}

fn validate_processor_declaration_bounds(
    profile: &InstallProfileDeclarations,
) -> Result<(), ForgeInstallerError> {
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
            || processor.sides.len() > 3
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

struct ResolvedProcessorArtifactContracts {
    external_inputs: HashMap<PortablePathKey, ExactProcessorInputContract>,
    final_inventory: HashMap<PortablePathKey, ExactProcessorFinalContract>,
}

#[derive(Clone)]
struct ExactProcessorInputContract {
    path: PortableRelativePath,
    contract: BoundProcessorInputContract,
}

struct ExactProcessorFinalContract {
    path: PortableRelativePath,
    sha1: Option<[u8; 20]>,
    size: Option<u64>,
}

fn resolved_processor_artifact_contracts(
    libraries: &[Library],
    embedded: &[AuthenticatedEmbeddedMavenArtifact],
) -> Result<ResolvedProcessorArtifactContracts, ForgeInstallerError> {
    let plans = library_artifact_plans_for(libraries, &default_environment())
        .map_err(|_| ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
    let mut external_inputs = HashMap::new();
    let mut final_inventory = HashMap::new();
    for plan in plans {
        let sha1 = match plan.expected.sha1.as_deref() {
            Some(value) => Some(
                decode_sha1(value)
                    .ok_or(ForgeInstallerError::InvalidForgeProcessorArtifactContract)?,
            ),
            None => None,
        };
        if let Some(sha1) = sha1
            && plan.source_url.is_some()
        {
            let input = ExactProcessorInputContract {
                path: plan.relative_path.clone(),
                contract: BoundProcessorInputContract {
                    sha1,
                    size: plan.expected.size,
                    source: BoundProcessorInputSource::Download,
                },
            };
            insert_exact_input_contract(&mut external_inputs, input)?;
        }
        insert_exact_final_contract(
            &mut final_inventory,
            ExactProcessorFinalContract {
                path: plan.relative_path,
                sha1,
                size: plan.expected.size,
            },
        )?;
    }
    for artifact in embedded {
        let mut sha1 = [0_u8; 20];
        sha1.copy_from_slice(&Sha1::digest(artifact.bytes()));
        let embedded_contract = ExactProcessorInputContract {
            path: artifact.relative_path().clone(),
            contract: BoundProcessorInputContract {
                sha1,
                size: Some(artifact.bytes().len() as u64),
                source: BoundProcessorInputSource::Embedded,
            },
        };
        let portable = portable_path_key(&embedded_contract.path);
        if let Some(final_contract) = final_inventory.get(&portable)
            && (final_contract.path != embedded_contract.path
                || final_contract
                    .sha1
                    .is_some_and(|sha1| sha1 != embedded_contract.contract.sha1)
                || final_contract
                    .size
                    .is_some_and(|size| Some(size) != embedded_contract.contract.size))
        {
            return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
        }
        if let Some(existing) = external_inputs.get(&portable) {
            if existing.path != embedded_contract.path
                || existing.contract.sha1 != embedded_contract.contract.sha1
                || existing
                    .contract
                    .size
                    .is_some_and(|size| Some(size) != embedded_contract.contract.size)
            {
                return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
            }
            external_inputs.insert(portable, embedded_contract);
        } else {
            insert_exact_input_contract(&mut external_inputs, embedded_contract)?;
        }
    }
    Ok(ResolvedProcessorArtifactContracts {
        external_inputs,
        final_inventory,
    })
}

fn insert_exact_input_contract(
    contracts: &mut HashMap<PortablePathKey, ExactProcessorInputContract>,
    contract: ExactProcessorInputContract,
) -> Result<(), ForgeInstallerError> {
    let portable = portable_path_key(&contract.path);
    match contracts.get(&portable) {
        Some(existing) if existing.path != contract.path => {
            Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        }
        Some(existing)
            if existing.contract.sha1 != contract.contract.sha1
                || existing.contract.size != contract.contract.size =>
        {
            Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract)
        }
        Some(_) => Ok(()),
        None => {
            contracts.insert(portable, contract);
            Ok(())
        }
    }
}

fn insert_exact_final_contract(
    contracts: &mut HashMap<PortablePathKey, ExactProcessorFinalContract>,
    contract: ExactProcessorFinalContract,
) -> Result<(), ForgeInstallerError> {
    let portable = portable_path_key(&contract.path);
    match contracts.get(&portable) {
        Some(existing) if existing.path != contract.path => {
            Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        }
        Some(existing) if existing.sha1 != contract.sha1 || existing.size != contract.size => {
            Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract)
        }
        Some(_) => Ok(()),
        None => {
            contracts.insert(portable, contract);
            Ok(())
        }
    }
}

fn validate_processor_data_keys(
    data: &BTreeMap<String, ProcessorDataDeclaration>,
) -> Result<(), ForgeInstallerError> {
    let mut casefold = HashSet::new();
    for key in data.keys() {
        if !valid_processor_token(key)
            || processor_builtin_token(key)
            || !casefold.insert(key.to_ascii_lowercase())
        {
            return Err(ForgeInstallerError::InvalidForgeProcessorData);
        }
    }
    Ok(())
}

fn referenced_client_processor_data(
    profile: &InstallProfileDeclarations,
) -> Result<BTreeSet<String>, ForgeInstallerError> {
    let mut referenced = BTreeSet::new();
    for processor in &profile.processors {
        if !validate_processor_sides(&processor.sides)? {
            continue;
        }
        for value in processor.outputs.keys().chain(processor.outputs.values()) {
            if let Some(token) = exact_delimited(value, '{', '}') {
                if !valid_processor_token(token) {
                    return Err(ForgeInstallerError::InvalidForgeProcessor);
                }
                referenced.insert(token.to_string());
            }
        }
        for arg in &processor.args {
            collect_processor_argument_tokens(arg, &mut referenced)?;
        }
    }
    referenced.retain(|token| !processor_builtin_token(token));
    Ok(referenced)
}

fn collect_processor_argument_tokens(
    arg: &str,
    referenced: &mut BTreeSet<String>,
) -> Result<(), ForgeInstallerError> {
    let mut chars = arg.chars().peekable();
    let mut quoted = false;
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                chars
                    .next()
                    .ok_or(ForgeInstallerError::InvalidForgeProcessor)?;
            }
            '\'' => quoted = !quoted,
            '{' if !quoted => {
                let mut token = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some('{' | '[' | ']') | None => {
                            return Err(ForgeInstallerError::InvalidForgeProcessor);
                        }
                        Some(value) => token.push(value),
                    }
                }
                if !valid_processor_token(&token) {
                    return Err(ForgeInstallerError::InvalidForgeProcessor);
                }
                referenced.insert(token);
            }
            _ => {}
        }
    }
    if quoted {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    Ok(())
}

fn valid_processor_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn processor_builtin_token(token: &str) -> bool {
    processor_builtin_token_kind(token).is_some()
}

fn processor_builtin_token_kind(token: &str) -> Option<ProcessorBuiltinToken> {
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

fn validate_processor_sides(sides: &[String]) -> Result<bool, ForgeInstallerError> {
    let mut seen = HashSet::new();
    for side in sides {
        if !matches!(side.as_str(), "client" | "server" | "extract") || !seen.insert(side.as_str())
        {
            return Err(ForgeInstallerError::InvalidForgeProcessor);
        }
    }
    Ok(sides.is_empty() || seen.contains("client"))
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
    data: &BTreeMap<String, BoundProcessorData>,
    current_outputs: &BTreeMap<PortablePathKey, String>,
    consumed: &mut BTreeMap<PortablePathKey, String>,
) -> Result<BoundProcessorArgument, ForgeInstallerError> {
    if arg.is_empty() || arg.chars().any(char::is_control) {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    if let Some(coordinate) = exact_delimited(arg, '[', ']') {
        let artifact = parse_processor_artifact(coordinate)?;
        let portable = portable_path_key(&artifact.relative_path);
        if let Some(expected) = current_outputs.get(&portable) {
            if expected != artifact.relative_path.as_str() {
                return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
            }
            return Ok(BoundProcessorArgument::OutputArtifact(artifact));
        }
        record_processor_dependency(consumed, &artifact)?;
        return Ok(BoundProcessorArgument::Artifact(artifact));
    }

    let mut chars = arg.chars().peekable();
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
            '\'' => {
                quoted = !quoted;
            }
            '{' if !quoted => {
                push_processor_literal(&mut parts, &mut literal);
                let mut token = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some('{' | '[' | ']') | None => {
                            return Err(ForgeInstallerError::InvalidForgeProcessor);
                        }
                        Some(value) => token.push(value),
                    }
                }
                if !valid_processor_token(&token) {
                    return Err(ForgeInstallerError::InvalidForgeProcessor);
                }
                if let Some(value) = data.get(&token) {
                    if let BoundProcessorData::Artifact(artifact) = value {
                        let portable = portable_path_key(&artifact.relative_path);
                        if let Some(expected) = current_outputs.get(&portable) {
                            if expected != artifact.relative_path.as_str() {
                                return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
                            }
                            parts.push(BoundProcessorArgumentPart::OutputToken(token));
                            continue;
                        }
                        record_processor_dependency(consumed, artifact)?;
                    }
                    parts.push(BoundProcessorArgumentPart::DataToken(token));
                } else if let Some(token) = processor_builtin_token_kind(&token) {
                    parts.push(BoundProcessorArgumentPart::BuiltinToken(token));
                } else {
                    return Err(ForgeInstallerError::InvalidForgeProcessor);
                }
            }
            '}' | '[' | ']' if !quoted => {
                return Err(ForgeInstallerError::InvalidForgeProcessor);
            }
            value => literal.push(value),
        }
    }
    if quoted {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    push_processor_literal(&mut parts, &mut literal);
    if parts.is_empty() {
        return Err(ForgeInstallerError::InvalidForgeProcessor);
    }
    Ok(BoundProcessorArgument::Template(parts))
}

fn push_processor_literal(parts: &mut Vec<BoundProcessorArgumentPart>, literal: &mut String) {
    if !literal.is_empty() {
        parts.push(BoundProcessorArgumentPart::Literal(std::mem::take(literal)));
    }
}

fn resolve_processor_output_artifact(
    value: &str,
    data: &BTreeMap<String, BoundProcessorData>,
) -> Result<BoundProcessorArtifact, ForgeInstallerError> {
    if let Some(coordinate) = exact_delimited(value, '[', ']') {
        return parse_processor_artifact(coordinate)
            .map_err(|_| ForgeInstallerError::InvalidForgeProcessorOutput);
    }
    let token = exact_delimited(value, '{', '}')
        .filter(|token| valid_processor_token(token))
        .ok_or(ForgeInstallerError::InvalidForgeProcessorOutput)?;
    match data.get(token) {
        Some(BoundProcessorData::Artifact(artifact)) => Ok(artifact.clone()),
        Some(BoundProcessorData::InstallerData(_) | BoundProcessorData::Literal(_)) | None => {
            Err(ForgeInstallerError::InvalidForgeProcessorOutput)
        }
    }
}

fn resolve_processor_output_sha1(
    value: &str,
    data: &BTreeMap<String, BoundProcessorData>,
) -> Result<[u8; 20], ForgeInstallerError> {
    let declared = if let Some(token) = exact_delimited(value, '{', '}') {
        if !valid_processor_token(token) {
            return Err(ForgeInstallerError::InvalidForgeProcessorOutput);
        }
        match data.get(token) {
            Some(BoundProcessorData::Literal(value)) => value.as_str(),
            Some(BoundProcessorData::Artifact(_) | BoundProcessorData::InstallerData(_)) | None => {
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

fn bind_processor_dependency_contracts(
    dependencies: &[BTreeMap<PortablePathKey, String>],
    producers: &HashMap<PortablePathKey, (String, usize)>,
    external: &HashMap<PortablePathKey, ExactProcessorInputContract>,
) -> Result<
    (
        BTreeMap<PortableRelativePath, BoundProcessorInputContract>,
        HashSet<PortablePathKey>,
    ),
    ForgeInstallerError,
> {
    let mut edges = vec![Vec::new(); dependencies.len()];
    for (consumer, inputs) in dependencies.iter().enumerate() {
        for input in inputs.keys() {
            if let Some((_, producer)) = producers.get(input) {
                edges[consumer].push(*producer);
            }
        }
    }
    let mut state = vec![0_u8; edges.len()];
    for node in 0..edges.len() {
        if processor_graph_has_cycle(node, &edges, &mut state) {
            return Err(ForgeInstallerError::ForgeProcessorDependencyCycle);
        }
    }
    let mut input_contracts = BTreeMap::new();
    let mut consumed_outputs = HashSet::new();
    for (consumer, inputs) in dependencies.iter().enumerate() {
        for (input, exact) in inputs {
            match producers.get(input) {
                Some((produced, _)) if produced != exact => {
                    return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
                }
                Some((_, producer)) if *producer >= consumer => {
                    return Err(ForgeInstallerError::InvalidForgeProcessor);
                }
                Some(_) => {
                    consumed_outputs.insert(input.clone());
                }
                None if external
                    .get(input)
                    .is_some_and(|contract| contract.path.as_str() == exact) =>
                {
                    let contract = external
                        .get(input)
                        .ok_or(ForgeInstallerError::InvalidForgeProcessorArtifactContract)?;
                    input_contracts.insert(contract.path.clone(), contract.contract.clone());
                }
                None if external.contains_key(input) => {
                    return Err(ForgeInstallerError::ForgeProcessorPortableAlias);
                }
                None => {
                    return Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract);
                }
            }
        }
    }
    Ok((input_contracts, consumed_outputs))
}

fn classify_processor_outputs(
    steps: &mut [BoundProcessorStep],
    consumed_outputs: &HashSet<PortablePathKey>,
    final_inventory: &HashMap<PortablePathKey, ExactProcessorFinalContract>,
) -> Result<(), ForgeInstallerError> {
    for output in steps.iter_mut().flat_map(|step| &mut step.outputs) {
        let portable = portable_path_key(&output.artifact.relative_path);
        let consumed_by_later_step = consumed_outputs.contains(&portable);
        if let Some(contract) = final_inventory.get(&portable) {
            if contract.path != output.artifact.relative_path
                || contract.sha1.is_some_and(|sha1| {
                    output.expectation != BoundProcessorOutputExpectation::ProviderSha1(sha1)
                })
            {
                return Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput);
            }
            output.role = BoundProcessorOutputRole::Terminal {
                expected_size: contract.size,
            };
        } else if consumed_by_later_step {
            output.role = BoundProcessorOutputRole::Intermediate;
        } else {
            return Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput);
        }
    }
    Ok(())
}

fn record_processor_dependency(
    dependencies: &mut BTreeMap<PortablePathKey, String>,
    artifact: &BoundProcessorArtifact,
) -> Result<(), ForgeInstallerError> {
    let portable = portable_path_key(&artifact.relative_path);
    match dependencies.get(&portable) {
        Some(existing) if existing != artifact.relative_path.as_str() => {
            Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        }
        Some(_) => Ok(()),
        None => {
            dependencies.insert(portable, artifact.relative_path.as_str().to_string());
            Ok(())
        }
    }
}

fn processor_graph_has_cycle(node: usize, edges: &[Vec<usize>], state: &mut [u8]) -> bool {
    match state[node] {
        1 => return true,
        2 => return false,
        _ => {}
    }
    state[node] = 1;
    if edges[node]
        .iter()
        .any(|dependency| processor_graph_has_cycle(*dependency, edges, state))
    {
        return true;
    }
    state[node] = 2;
    false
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

fn declared_embedded_maven_paths(
    libraries: &[Library],
    install_profile: Option<&InstallProfileDeclarations>,
) -> Result<HashMap<PortablePathKey, String>, ForgeInstallerError> {
    let mut allowed = HashMap::new();
    for library in libraries {
        insert_coordinate_path(&mut allowed, &library.name)?;
        if let Some(downloads) = library.downloads.as_ref() {
            if let Some(artifact) = downloads.artifact.as_ref()
                && !artifact.path.trim().is_empty()
            {
                insert_declared_path(&mut allowed, &artifact.path)?;
            }
            for artifact in downloads.classifiers.values() {
                if !artifact.path.trim().is_empty() {
                    insert_declared_path(&mut allowed, &artifact.path)?;
                }
            }
        }
    }
    if let Some(profile) = install_profile {
        for processor in &profile.processors {
            insert_coordinate_path(&mut allowed, &processor.jar)?;
            for coordinate in &processor.classpath {
                insert_coordinate_path(&mut allowed, coordinate)?;
            }
        }
        for data in profile.data.values() {
            let value = data.client.trim();
            if let Some(coordinate) = value
                .strip_prefix('[')
                .and_then(|value| value.strip_suffix(']'))
            {
                insert_coordinate_path(&mut allowed, coordinate)?;
            }
        }
    }
    Ok(allowed)
}

fn insert_coordinate_path(
    paths: &mut HashMap<PortablePathKey, String>,
    coordinate: &str,
) -> Result<(), ForgeInstallerError> {
    if coordinate.trim().is_empty() {
        return Ok(());
    }
    let path = maven_to_path(coordinate);
    if path.as_os_str().is_empty() {
        return Err(ForgeInstallerError::InvalidEntryPath);
    }
    let path = PortableRelativePath::from_path(&path)
        .map_err(|_| ForgeInstallerError::InvalidEntryPath)?;
    insert_portable_path(paths, &path).map(|_| ())
}

fn insert_declared_path(
    paths: &mut HashMap<PortablePathKey, String>,
    path: &str,
) -> Result<(), ForgeInstallerError> {
    let portable =
        PortableRelativePath::new_exact(path).map_err(|_| ForgeInstallerError::InvalidEntryPath)?;
    insert_portable_path(paths, &portable).map(|_| ())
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
        if legacy_signed_metadata_entry_is_skipped(&entry_name) {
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

fn legacy_signed_metadata_entry_is_skipped(name: &str) -> bool {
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
        BoundProcessorDisposition, BoundProcessorNetworkInput, BoundProcessorPlan,
        ForgeInstallerError, MAX_INSTALLER_EMBEDDED_ENTRY_BYTES, MAX_INSTALLER_PROFILE_ENTRY_BYTES,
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
        match bound.processor_disposition() {
            BoundProcessorDisposition::TypedRunnable(plan) => plan,
            _ => panic!("typed processor plan"),
        }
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
        assert!(matches!(
            empty.processor_disposition(),
            BoundProcessorDisposition::EmptyClientWork
        ));
        let mut server_only = install;
        server_only["processors"] = serde_json::json!([
            {"sides":["server"]},
            {"sides":["extract"]}
        ]);
        let server_only = bind_modern_fixture_with_entries(&forge, &version, &server_only, &[])
            .expect("server-only Forge profile");
        assert!(matches!(
            server_only.processor_disposition(),
            BoundProcessorDisposition::EmptyClientWork
        ));

        let legacy = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeLegacyInstaller,
            "1.7.10",
            "10.13.4.1614-1.7.10",
        );
        let legacy_profile = legacy_binding_profile(&legacy);
        let legacy_bound =
            bind_legacy_fixture_plan(&legacy, &legacy_profile).expect("true legacy profile");
        assert!(matches!(
            legacy_bound.processor_disposition(),
            BoundProcessorDisposition::LegacyNoClientWork
        ));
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
        assert!(matches!(
            processor_plan.steps[0].action,
            super::BoundProcessorAction::Java
        ));
        assert_eq!(processor_plan.steps[0].outputs.len(), 1);
        assert_eq!(processor_plan.installer_data.len(), 1);
    }

    #[test]
    fn official_forge_client_recipe_binds_native_preparation_and_all_runtime_outputs() {
        let (record, version, install) = official_forge_client_fixture();
        let bound = bind_modern_fixture_with_entries(
            &record,
            &version,
            &install,
            &[("data/client.lzma", b"patches")],
        )
        .expect("official client recipe");
        let plan = typed_plan(&bound);
        assert_eq!(plan.steps.len(), 6);
        assert!(matches!(
            plan.steps[0].action,
            super::BoundProcessorAction::ExtractMcpMappings { .. }
        ));
        assert!(matches!(
            plan.steps[1].action,
            super::BoundProcessorAction::DownloadMojmaps
        ));
        assert!(matches!(
            plan.steps[3].action,
            super::BoundProcessorAction::SplitJar
        ));
        assert!(
            [2, 4, 5]
                .into_iter()
                .all(|index| matches!(plan.steps[index].action, super::BoundProcessorAction::Java))
        );
        let terminals = plan
            .steps
            .iter()
            .flat_map(|step| &step.outputs)
            .filter(|output| {
                matches!(
                    output.role,
                    super::BoundProcessorOutputRole::Terminal { .. }
                )
            })
            .map(|output| (output.artifact.coordinate.as_str(), &output.expectation))
            .collect::<Vec<_>>();
        assert_eq!(terminals.len(), 3);
        assert_eq!(
            terminals
                .iter()
                .map(|(coordinate, _)| *coordinate)
                .collect::<Vec<_>>(),
            [
                "net.minecraft:client:1.20.1-20230612.114412:extra",
                "net.minecraft:client:1.20.1-20230612.114412:srg",
                "net.minecraftforge:forge:1.20.1-47.4.10:client",
            ]
        );
        assert!(matches!(
            terminals[0].1,
            super::BoundProcessorOutputExpectation::ProviderSha1(_)
        ));
        assert!(matches!(
            terminals[1].1,
            super::BoundProcessorOutputExpectation::Derived(_)
        ));
        assert!(matches!(
            terminals[2].1,
            super::BoundProcessorOutputExpectation::ProviderSha1(_)
        ));
        assert_eq!(
            plan.steps[0].outputs[0].expectation,
            plan.steps[4].outputs[0].expectation
        );
        assert_eq!(
            plan.steps[0].outputs[0].artifact.relative_path.as_str(),
            "de/oceanlabs/mcp/mcp_config/1.20.1-20230612.114412/mcp_config-1.20.1-20230612.114412-mappings.txt"
        );
        assert!(plan.input_artifacts.keys().any(|path| {
            path.as_str()
                .ends_with("mcp_config-1.20.1-20230612.114412.zip")
        }));
        let BoundForgeInstallExecution::Run(execution) = bound
            .into_install_execution()
            .expect("terminal library declarations")
        else {
            panic!("runnable Forge client recipe");
        };
        assert!(execution.into_declared_reconstruction().is_err());
    }

    #[test]
    fn official_forge_recipe_rejects_tool_argument_coordinate_and_output_drift() {
        let (record, version, install) = official_forge_client_fixture();
        let mut cases = Vec::new();
        for (field, value) in [
            ("jar", serde_json::json!("other:installertools:1.4.1")),
            ("args", serde_json::json!(["--task", "UNKNOWN"])),
            (
                "outputs",
                serde_json::json!({"[other:artifact:1]":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"}),
            ),
        ] {
            let mut changed = install.clone();
            changed["processors"][0][field] = value;
            cases.push(changed);
        }
        for token in [
            "MCP_VERSION",
            "MAPPINGS",
            "MOJMAPS",
            "MERGED_MAPPINGS",
            "MC_SLIM",
            "MC_EXTRA",
            "MC_SRG",
            "PATCHED",
            "BINPATCH",
        ] {
            let mut changed = install.clone();
            changed["data"][token]["client"] = if token == "MCP_VERSION" {
                "'wrong'".into()
            } else {
                "[other:artifact:1]".into()
            };
            cases.push(changed);
        }
        let mut changed = install.clone();
        changed["processors"][5]["outputs"] = serde_json::json!({
            "{PATCHED}":"'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'"
        });
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"][4]["outputs"] = serde_json::json!({
            "{MC_SRG}":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'",
            "{PATCHED}":"{PATCHED_SHA}"
        });
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"].as_array_mut().unwrap().remove(2);
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"].as_array_mut().unwrap().swap(2, 4);
        cases.push(changed);
        let mut changed = install.clone();
        changed["libraries"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "name":"net.minecraft:client:1.20.1-20230612.114412:extra",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            }));
        cases.push(changed);
        for changed in cases {
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")],
                )
                .is_err()
            );
        }
        let mut changed = version;
        changed["arguments"]["game"][9] = "wrong-mcp".into();
        assert!(
            bind_modern_fixture_with_entries(
                &record,
                &changed,
                &install,
                &[("data/client.lzma", b"patches")],
            )
            .is_err()
        );
    }

    #[test]
    fn official_forge_recipe_rejects_source_listed_intermediates_as_runtime_libraries() {
        let (record, version, install) = official_forge_client_fixture();
        for coordinate in [
            "de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412:mappings@txt",
            "net.minecraft:client:1.20.1-20230612.114412:mappings@txt",
            "de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412:mappings-merged@txt",
            "net.minecraft:client:1.20.1-20230612.114412:slim",
        ] {
            let path = PortableRelativePath::from_path(&crate::launch::maven_to_path(coordinate))
                .expect("portable intermediate path");
            let mut changed = install.clone();
            changed["libraries"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "name":coordinate,
                    "downloads":{"artifact":{
                        "path":path.as_str(),
                        "url":""
                    }}
                }));
            assert!(matches!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")],
                ),
                Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput)
            ));
        }
    }

    #[test]
    fn official_srg_forge_recipe_binds_exact_identity_and_generated_outputs() {
        let (record, mut version, mut install) = srg_forge_client_fixture();
        let entries = embed_small_roots(&mut version, &mut install);
        let bound =
            bind_modern_fixture_with_entries(&record, &version, &install, &borrow(&entries))
                .expect("official Forge 36.2.34 client recipe");
        let plan = typed_plan(&bound);
        assert_eq!(plan.steps.len(), 4);
        assert!(matches!(
            plan.steps[0].action,
            super::BoundProcessorAction::ExtractMcpMappings { .. }
        ));
        assert!(matches!(
            plan.steps[1].action,
            super::BoundProcessorAction::SplitJar
        ));
        assert!(matches!(
            plan.steps[0].outputs[0].expectation,
            super::BoundProcessorOutputExpectation::Derived(_)
        ));
        assert!(matches!(
            plan.steps[2].outputs[0].expectation,
            super::BoundProcessorOutputExpectation::Derived(_)
        ));
        assert_eq!(
            plan.steps[3].outputs[0].expectation,
            super::BoundProcessorOutputExpectation::ProviderSha1(
                crate::download::decode_sha1("f0b1ece7b16290e61d1cd76b67b94ae499ecdd9a").unwrap()
            )
        );
        assert_eq!(
            plan.steps
                .iter()
                .flat_map(|step| &step.outputs)
                .filter(|output| matches!(
                    output.role,
                    super::BoundProcessorOutputRole::Terminal { .. }
                ))
                .count(),
            3
        );
        assert!(matches!(
            bound.into_install_execution().unwrap(),
            BoundForgeInstallExecution::Run(_)
        ));
    }

    #[test]
    fn official_installers_of_every_generation_bind_their_client_recipe() {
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
            let bind = |version: &serde_json::Value, install: &serde_json::Value| {
                bind_modern_fixture_with_entries(&record, version, install, &borrow(&entries))
            };
            let plan = bind(&version, &install).expect(&record.version_id);
            let outputs = typed_plan(&plan)
                .steps
                .iter()
                .flat_map(|step| &step.outputs);
            let (runtime, unproven): (Vec<_>, Vec<_>) = outputs
                .filter(|output| {
                    matches!(
                        output.role,
                        super::BoundProcessorOutputRole::Terminal { .. }
                    )
                })
                .partition(|output| {
                    matches!(
                        output.expectation,
                        super::BoundProcessorOutputExpectation::ProviderSha1(_)
                    )
                });
            bound.push((
                format!("{} {}", record.component_name, record.minecraft_version),
                typed_plan(&plan).steps.len(),
                runtime.len(),
                unproven.len(),
            ));

            // This installer declares all that it makes, so its step can be any program.
            if record.minecraft_version == "26.1" {
                continue;
            }
            let last = install["processors"].as_array().unwrap().len() - 1;
            let mut changed = install.clone();
            changed["processors"][last]["args"][0] = "--unknown".into();
            assert!(bind(&version, &changed).is_err());
            let mut changed = install.clone();
            changed["data"]["PATCHED"]["client"] = "[foreign:artifact:1]".into();
            assert!(bind(&version, &changed).is_err());
            let mut changed = version.clone();
            changed["mainClass"] = "foreign.Main".into();
            assert!(bind(&changed, &install).is_err());
            let mut changed = version.clone();
            let game = changed["arguments"]["game"].as_array_mut().unwrap();
            game.extend(["--fml.mcVersion".into(), "1.0".into()]);
            assert!(bind(&changed, &install).is_err());
        }
        let expected = [
            ("Forge 1.13.2", 4, 2, 1),
            ("Forge 1.14.4", 4, 2, 1),
            ("Forge 1.17.1", 6, 1, 2),
            ("Forge 1.20.3", 5, 1, 0),
            ("Forge 1.20.6", 3, 1, 0),
            ("Forge 1.21.11", 3, 1, 0),
            ("Forge 26.1", 1, 1, 0),
            ("NeoForge 1.20.3", 6, 0, 3),
            ("NeoForge 1.21.9", 6, 0, 3),
            ("NeoForge 1.21.11", 2, 0, 1),
            ("NeoForge 26.4.1", 1, 0, 1),
        ];
        assert_eq!(
            bound,
            expected.map(|(name, steps, proven, derived)| (
                name.to_owned(),
                steps,
                proven,
                derived
            ))
        );
    }

    #[test]
    fn official_srg_forge_recipe_rejects_identity_tools_and_output_drift() {
        let (record, version, install) = srg_forge_client_fixture();
        for (field, value) in [
            ("path", "net.minecraftforge:forge:1.16.5-36.2.34:shim"),
            ("minecraft", "1.16.4"),
            ("version", "1.16.5-forge-36.2.35"),
        ] {
            let mut changed = install.clone();
            changed[field] = value.into();
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")]
                )
                .is_err()
            );
        }
        let mut cases = Vec::new();
        let mut changed = install.clone();
        changed.as_object_mut().unwrap().remove("path");
        cases.push(changed);
        let mut changed = install.clone();
        changed["spec"] = 1.into();
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"][2]["jar"] =
            "net.minecraftforge:ForgeAutoRenamingTool:0.1.22:all".into();
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"][2]["args"][0] = "--input".into();
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"][1]["outputs"]["{MC_EXTRA}"] =
            "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'".into();
        cases.push(changed);
        for changed in cases {
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")]
                )
                .is_err()
            );
        }
        for (field, value) in [
            ("mainClass", "cpw.mods.bootstraplauncher.BootstrapLauncher"),
            ("inheritsFrom", "1.16.4"),
        ] {
            let mut changed = version.clone();
            changed[field] = value.into();
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &changed,
                    &install,
                    &[("data/client.lzma", b"patches")]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn official_forge_recipe_preserves_provider_hashes_and_scopes_derivation_to_binding() {
        let (record, version, install) = official_forge_client_fixture();
        let bind = |install: &serde_json::Value| {
            bind_modern_fixture_with_entries(
                &record,
                &version,
                install,
                &[("data/client.lzma", b"patches")],
            )
            .expect("official client recipe")
        };
        let first = bind(&install);
        let second = bind(&install);
        assert_ne!(
            typed_plan(&first).steps[4].outputs[0].expectation,
            typed_plan(&second).steps[4].outputs[0].expectation
        );
        let mut declared = install.clone();
        declared["data"]["MC_SRG_SHA"] =
            serde_json::json!({"client":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"});
        let bound = bind(&declared);
        assert_eq!(
            typed_plan(&bound).steps[4].outputs[0].expectation,
            super::BoundProcessorOutputExpectation::ProviderSha1([0xaa; 20])
        );
        declared["processors"][4]["outputs"] = serde_json::json!({
            "{MC_SRG}":"'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'"
        });
        assert!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &declared,
                &[("data/client.lzma", b"patches")],
            )
            .is_err()
        );
    }

    #[test]
    fn official_neoforge_recipe_binds_derived_outputs_and_exact_runtime_inventory() {
        let (record, version, install) = official_neoforge_client_fixture();
        let bind = || {
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &install,
                &[("data/client.lzma", b"patches")],
            )
            .expect("official NeoForge recipe")
        };
        let bound = bind();
        let plan = typed_plan(&bound);
        assert_eq!(plan.steps.len(), 6);
        assert!(matches!(
            plan.steps[0].action,
            super::BoundProcessorAction::ExtractMcpMappings { .. }
        ));
        assert!(matches!(
            plan.steps[1].action,
            super::BoundProcessorAction::DownloadMojmaps
        ));
        assert!(matches!(
            plan.steps[3].action,
            super::BoundProcessorAction::SplitJar
        ));
        assert!(
            [2, 4, 5]
                .into_iter()
                .all(|index| matches!(plan.steps[index].action, super::BoundProcessorAction::Java))
        );
        let expected = &plan.steps[0].outputs[0].expectation;
        assert!(matches!(
            expected,
            super::BoundProcessorOutputExpectation::Derived(_)
        ));
        assert!(
            plan.steps
                .iter()
                .flat_map(|step| &step.outputs)
                .all(|output| &output.expectation == expected)
        );
        assert_ne!(
            expected,
            &typed_plan(&bind()).steps[0].outputs[0].expectation
        );
        let terminals = plan
            .steps
            .iter()
            .flat_map(|step| &step.outputs)
            .filter(|output| {
                matches!(
                    output.role,
                    super::BoundProcessorOutputRole::Terminal { .. }
                )
            })
            .map(|output| output.artifact.coordinate.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            terminals,
            [
                "net.minecraft:client:1.21.1-20240808.144430:extra",
                "net.minecraft:client:1.21.1-20240808.144430:srg",
                "net.neoforged:neoforge:21.1.252:client",
            ]
        );
        assert!(plan.input_artifacts.keys().any(|path| {
            path.as_str()
                .ends_with("neoform-1.21.1-20240808.144430.zip")
        }));
        let BoundForgeInstallExecution::Run(execution) = bound
            .into_install_execution()
            .expect("runtime declarations")
        else {
            panic!("runnable NeoForge recipe");
        };
        assert!(execution.into_declared_reconstruction().is_err());
    }

    #[test]
    fn official_neoforge_recipe_rejects_cross_family_tools_arguments_and_data() {
        let (record, version, install) = official_neoforge_client_fixture();
        let (_, _, forge) = official_forge_client_fixture();
        let mut cases = Vec::new();
        for index in 0..6 {
            let mut changed = install.clone();
            changed["processors"][index]["jar"] = forge["processors"][index]["jar"].clone();
            cases.push(changed);
            let mut changed = install.clone();
            changed["processors"][index]["args"]
                .as_array_mut()
                .unwrap()
                .push("--unknown".into());
            cases.push(changed);
        }
        for token in [
            "MCP_VERSION",
            "MAPPINGS",
            "MOJMAPS",
            "MERGED_MAPPINGS",
            "MC_SLIM",
            "MC_EXTRA",
            "MC_SRG",
            "PATCHED",
            "BINPATCH",
        ] {
            let mut changed = install.clone();
            changed["data"][token]["client"] = if token == "MCP_VERSION" {
                "'20240808.144430'".into()
            } else {
                "[foreign:artifact:1]".into()
            };
            cases.push(changed);
        }
        let mut changed = install.clone();
        changed["processors"][5]["jar"] = "net.neoforged.installertools:binarypatcher:2.1.2".into();
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"][5]["outputs"] =
            serde_json::json!({"{MC_SRG}":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"});
        cases.push(changed);
        let mut changed = install.clone();
        changed["processors"].as_array_mut().unwrap().swap(2, 4);
        cases.push(changed);
        for (index, changed) in cases.into_iter().enumerate() {
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")]
                )
                .is_err(),
                "case {index}"
            );
        }
        let mut incomplete = install;
        incomplete["processors"].as_array_mut().unwrap().remove(2);
        assert!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &incomplete,
                &[("data/client.lzma", b"patches")],
            )
            .is_err()
        );
    }

    #[test]
    fn official_neoforge_recipe_rejects_profile_and_runtime_identity_drift() {
        let (record, version, install) = official_neoforge_client_fixture();
        for (field, value) in [
            ("profile", "forge"),
            ("version", "neoforge-21.1.251"),
            ("minecraft", "1.21"),
            ("path", "net.neoforged:neoforge:21.1.252"),
        ] {
            let mut changed = install.clone();
            changed[field] = value.into();
            assert!(matches!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")]
                ),
                Err(ForgeInstallerError::IdentityMismatch)
            ));
        }
        let mut cases = Vec::new();
        for index in [1, 3, 5, 7, 9] {
            let mut changed = version.clone();
            changed["arguments"]["game"][index] = "wrong".into();
            cases.push(changed);
        }
        let mut changed = version.clone();
        changed["arguments"]["game"]
            .as_array_mut()
            .unwrap()
            .extend(["--fml.neoFormVersion".into(), "20240808.144430".into()]);
        cases.push(changed);
        let mut changed = version.clone();
        changed["libraries"] = serde_json::json!([]);
        cases.push(changed);
        let mut changed = version.clone();
        changed["libraries"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"name":"net.neoforged.fancymodloader:loader:4.0.43"}));
        cases.push(changed);
        for field in ["id", "inheritsFrom", "mainClass"] {
            let mut changed = version.clone();
            changed[field] = "wrong".into();
            cases.push(changed);
        }
        for changed in cases {
            assert!(
                bind_modern_fixture_with_entries(
                    &record,
                    &changed,
                    &install,
                    &[("data/client.lzma", b"patches")]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn official_neoforge_recipe_rejects_intermediate_runtime_promotion() {
        let (record, version, install) = official_neoforge_client_fixture();
        for coordinate in [
            "net.neoforged:neoform:1.21.1-20240808.144430:mappings@txt",
            "net.minecraft:client:1.21.1-20240808.144430:mappings@txt",
            "net.neoforged:neoform:1.21.1-20240808.144430:mappings-merged@txt",
            "net.minecraft:client:1.21.1-20240808.144430:slim",
        ] {
            let path = PortableRelativePath::from_path(&crate::launch::maven_to_path(coordinate))
                .expect("portable output path");
            let mut changed = install.clone();
            changed["libraries"].as_array_mut().unwrap().push(serde_json::json!({"name":coordinate,"downloads":{"artifact":{"path":path.as_str(),"url":""}}}));
            assert!(matches!(
                bind_modern_fixture_with_entries(
                    &record,
                    &version,
                    &changed,
                    &[("data/client.lzma", b"patches")]
                ),
                Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput)
            ));
        }
    }

    #[test]
    fn official_neoforge_recipe_preserves_authored_hashes_without_bypassing_actions() {
        let (record, version, mut install) = official_neoforge_client_fixture();
        for (index, tokens) in [
            vec!["MAPPINGS"],
            vec!["MOJMAPS"],
            vec!["MERGED_MAPPINGS"],
            vec!["MC_SLIM", "MC_EXTRA"],
            vec!["MC_SRG"],
            vec!["PATCHED"],
        ]
        .into_iter()
        .enumerate()
        {
            install["processors"][index]["outputs"] = serde_json::Value::Object(
                tokens
                    .into_iter()
                    .map(|token| {
                        (
                            format!("{{{token}}}"),
                            "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'".into(),
                        )
                    })
                    .collect(),
            );
        }
        let bound = bind_modern_fixture_with_entries(
            &record,
            &version,
            &install,
            &[("data/client.lzma", b"patches")],
        )
        .expect("provider-authored recipe outputs");
        let plan = typed_plan(&bound);
        assert!(matches!(
            plan.steps[0].action,
            super::BoundProcessorAction::ExtractMcpMappings { .. }
        ));
        assert!(matches!(
            plan.steps[1].action,
            super::BoundProcessorAction::DownloadMojmaps
        ));
        assert!(matches!(
            plan.steps[3].action,
            super::BoundProcessorAction::SplitJar
        ));
        assert!(
            plan.steps
                .iter()
                .flat_map(|step| &step.outputs)
                .all(|output| output.expectation
                    == super::BoundProcessorOutputExpectation::ProviderSha1([0xaa; 20]))
        );
        install["data"]["PATCHED_SHA"] =
            serde_json::json!({"client":"'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'"});
        assert!(matches!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &install,
                &[("data/client.lzma", b"patches")]
            ),
            Err(ForgeInstallerError::InvalidForgeProcessorOutput)
        ));
        install["data"]["PATCHED_SHA"]["client"] =
            "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'".into();
        install["processors"][2]["args"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(matches!(
            bind_modern_fixture_with_entries(
                &record,
                &version,
                &install,
                &[("data/client.lzma", b"patches")]
            ),
            Err(ForgeInstallerError::InvalidForgeProcessor)
        ));
    }

    #[test]
    fn forge_binding_rejects_runnable_processor_without_outputs() {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.21.5",
            "55.0.0",
        );
        let (version, mut install) = modern_binding_profiles(&record);
        install["processors"] = serde_json::json!([{
            "jar": "net.minecraftforge:binarypatcher:1.1.1:fatjar",
            "sides": ["client"]
        }]);

        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &install, &[]),
            Err(ForgeInstallerError::InvalidForgeProcessor)
        ));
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
                .library_declarations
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
    fn spec_zero_forge_binds_outputs_while_an_unknown_neoforge_step_is_refused() {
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
        assert!(matches!(
            bound.processor_disposition(),
            BoundProcessorDisposition::TypedRunnable(_)
        ));

        let neo = binding_record(
            LoaderComponentId::NeoForge,
            LoaderInstallStrategy::NeoForgeModern,
            "1.21.5",
            "21.5.74",
        );
        let (version, mut install) = modern_binding_profiles(&neo);
        install["processors"] = serde_json::json!([{
            "jar": "net.neoforged.installertools:installertools:2.1.3"
        }]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&neo, &version, &install, &[]),
            Err(ForgeInstallerError::InvalidForgeProcessor)
        ));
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
    fn processor_binding_rejects_bad_outputs_sides_and_argument_tokens() {
        let (record, version, install) = forge_processor_fixture();
        let mut cases = Vec::new();

        let mut bad_digest = install.clone();
        bad_digest["processors"][0]["outputs"]["{PATCHED}"] = "not-a-sha1".into();
        cases.push(bad_digest);
        let mut unquoted_digest = install.clone();
        unquoted_digest["processors"][0]["outputs"]["{PATCHED}"] =
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        cases.push(unquoted_digest);
        let mut unknown_side = install.clone();
        unknown_side["processors"][0]["sides"] = serde_json::json!(["client", "unknown"]);
        cases.push(unknown_side);
        let mut unknown_token = install.clone();
        unknown_token["processors"][0]["args"] = serde_json::json!(["{UNKNOWN}"]);
        cases.push(unknown_token);
        let mut embedded_artifact = install.clone();
        embedded_artifact["processors"][0]["args"] = serde_json::json!(["prefix[g:a:1]"]);
        cases.push(embedded_artifact);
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

        let mut sha256_only = install.clone();
        *sha256_only["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .last_mut()
            .expect("processor library") = serde_json::json!({
            "name":"example:processor:1.0",
            "sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        });

        for invalid in [rule_excluded, divergent_path, sha256_only] {
            assert!(matches!(
                bind_modern_fixture_with_entries(&record, &version, &invalid, &[]),
                Err(ForgeInstallerError::InvalidForgeProcessorArtifactContract)
            ));
        }
    }

    #[test]
    fn processor_binding_accepts_downloader_verified_legacy_maven_sha1() {
        let (record, version, mut install) = forge_processor_fixture();
        *install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .last_mut()
            .expect("processor library") = serde_json::json!({
            "name":"example:processor:1.0",
            "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        });

        bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("legacy Maven SHA-1 is part of the downloader contract");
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
        let contract = plan
            .input_artifacts
            .values()
            .next()
            .expect("bound input contract");
        assert!(matches!(
            contract.source,
            super::BoundProcessorInputSource::Embedded
        ));
        assert_eq!(contract.size, Some(9));
    }

    #[test]
    fn processor_binding_rejects_non_inventory_and_conflicting_terminal_outputs() {
        let (record, version, install) = forge_processor_fixture();

        let mut non_inventory = install.clone();
        non_inventory["data"]["PATCHED"]["client"] = "[example:unmanaged:1.0]".into();
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &non_inventory, &[]),
            Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput)
        ));

        let mut conflicting_version = version;
        conflicting_version["libraries"][1]["sha1"] =
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        let mut conflicting_digest = install;
        conflicting_digest["data"]["PATCHED_SHA"]["client"] =
            "'cccccccccccccccccccccccccccccccccccccccc'".into();
        assert!(matches!(
            bind_modern_fixture_with_entries(
                &record,
                &conflicting_version,
                &conflicting_digest,
                &[],
            ),
            Err(ForgeInstallerError::InvalidForgeProcessorFinalOutput)
        ));
    }

    #[test]
    fn processor_output_digest_authenticates_checksumless_selected_final_library() {
        let (record, version, install) = forge_processor_fixture();

        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("processor output supplies final SHA-1 authority");
        let plan = typed_plan(&bound);
        assert!(matches!(
            plan.steps[0].outputs[0].role,
            super::BoundProcessorOutputRole::Terminal {
                expected_size: None,
            }
        ));
    }

    #[test]
    fn processor_binding_classifies_consumed_outputs_as_intermediate_only() {
        let (record, version, mut install) = forge_processor_fixture();
        install["data"]["INTERMEDIATE"] =
            serde_json::json!({"client":"[example:intermediate:1.0]"});
        install["data"]["INTERMEDIATE_SHA"] = serde_json::json!({
            "client":"'cccccccccccccccccccccccccccccccccccccccc'"
        });
        install["processors"] = serde_json::json!([
            {
                "jar":"example:processor:1.0",
                "args":["{INTERMEDIATE}"],
                "outputs":{"{INTERMEDIATE}":"{INTERMEDIATE_SHA}"}
            },
            {
                "jar":"example:processor:1.0",
                "args":["{INTERMEDIATE}","{PATCHED}"],
                "outputs":{"{PATCHED}":"{PATCHED_SHA}"}
            }
        ]);

        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("bound processor chain");
        let plan = typed_plan(&bound);
        assert!(matches!(
            plan.steps[0].outputs[0].role,
            super::BoundProcessorOutputRole::Intermediate
        ));
        assert!(matches!(
            plan.steps[1].outputs[0].role,
            super::BoundProcessorOutputRole::Terminal {
                expected_size: None,
            }
        ));
        let execution = bound.into_install_execution().expect("install execution");
        let (_, jobs) = execution
            .into_network_install()
            .expect("classified network install")
            .into_parts();
        assert!(!jobs.iter().any(|classified| {
            classified.job().relative_path
                == crate::portable_path::PortableRelativePath::new(
                    "example/intermediate/1.0/intermediate-1.0.jar",
                )
                .expect("intermediate path")
        }));
        assert!(!jobs.iter().any(|classified| {
            classified.job().relative_path
                == crate::portable_path::PortableRelativePath::new(
                    "net/minecraftforge/forge/1.21.5-55.0.0/forge-1.21.5-55.0.0-client.jar",
                )
                .expect("terminal path")
        }));
    }

    #[test]
    fn processor_output_can_be_both_final_inventory_and_a_later_input() {
        let (record, version, mut install) = forge_processor_fixture();
        install["data"]["FIRST"] = serde_json::json!({"client":"[example:first:1.0]"});
        install["data"]["FIRST_SHA"] = serde_json::json!({
            "client":"'cccccccccccccccccccccccccccccccccccccccc'"
        });
        install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .push(serde_json::json!({
                "name":"example:first:1.0",
                "sha1":"cccccccccccccccccccccccccccccccccccccccc",
                "size":2
            }));
        install["processors"] = serde_json::json!([
            {
                "jar":"example:processor:1.0",
                "args":["{FIRST}"],
                "outputs":{"{FIRST}":"{FIRST_SHA}"}
            },
            {
                "jar":"example:processor:1.0",
                "args":["{FIRST}","{PATCHED}"],
                "outputs":{"{PATCHED}":"{PATCHED_SHA}"}
            }
        ]);

        let bound = bind_modern_fixture_with_entries(&record, &version, &install, &[])
            .expect("output with final and dependency roles");
        let plan = typed_plan(&bound);
        assert!(matches!(
            plan.steps[0].outputs[0].role,
            super::BoundProcessorOutputRole::Terminal {
                expected_size: Some(2),
            }
        ));
        let execution = bound.into_install_execution().expect("install execution");
        let (_, jobs) = execution
            .into_network_install()
            .expect("classified network install")
            .into_parts();
        assert!(!jobs.iter().any(|classified| {
            classified.job().relative_path
                == crate::portable_path::PortableRelativePath::new(
                    "example/first/1.0/first-1.0.jar",
                )
                .expect("terminal final path")
        }));
    }

    #[test]
    fn processor_binding_rejects_aliases_multiple_producers_and_dependency_cycles() {
        let (record, version, install) = forge_processor_fixture();

        let mut multiple = install.clone();
        let duplicate = multiple["processors"][0].clone();
        multiple["processors"]
            .as_array_mut()
            .expect("processors")
            .push(duplicate);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &multiple, &[]),
            Err(ForgeInstallerError::MultipleForgeProcessorProducers)
        ));

        let mut alias = install.clone();
        alias["processors"][0]["outputs"] = serde_json::json!({
            "[Example:Output:1.0]": "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'",
            "[example:output:1.0]": "'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'"
        });
        alias["processors"][0]["args"] = serde_json::json!([]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &alias, &[]),
            Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        ));

        let cycle = cyclic_processor_fixture(&install, true);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &cycle, &[]),
            Err(ForgeInstallerError::ForgeProcessorDependencyCycle)
        ));
        let forward = cyclic_processor_fixture(&install, false);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &forward, &[]),
            Err(ForgeInstallerError::InvalidForgeProcessor)
        ));

        let mut self_dependency = install.clone();
        self_dependency["processors"][0]["args"] = serde_json::json!([]);
        self_dependency["processors"][0]["outputs"] = serde_json::json!({
            "[example:processor:1.0]":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"
        });
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &self_dependency, &[]),
            Err(ForgeInstallerError::ForgeProcessorDependencyCycle)
        ));

        let mut prior = cyclic_processor_fixture(&install, true);
        prior["processors"][0]["args"] = serde_json::json!(["{A}"]);
        prior["processors"][1]["args"] = serde_json::json!(["{A}", "{B}"]);
        bind_modern_fixture_with_entries(&record, &version, &prior, &[])
            .expect("prior authenticated processor output");

        let mut direct_digest = install.clone();
        direct_digest["processors"][0]["outputs"]["{PATCHED}"] =
            "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'".into();
        bind_modern_fixture_with_entries(&record, &version, &direct_digest, &[])
            .expect("quoted direct output digest");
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
            matches!(
                jar_alias_error,
                ForgeInstallerError::PortablePathAlias
                    | ForgeInstallerError::ForgeProcessorPortableAlias
            ),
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
                | Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        ));

        let mut current_output_alias = install.clone();
        current_output_alias["data"]["PATCHED_ALIAS"] = serde_json::json!({
            "client":"[net.minecraftforge:Forge:1.21.5-55.0.0:client]"
        });
        current_output_alias["processors"][0]["args"] = serde_json::json!(["{PATCHED_ALIAS}"]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &current_output_alias, &[]),
            Err(ForgeInstallerError::PortablePathAlias)
                | Err(ForgeInstallerError::ForgeProcessorPortableAlias)
        ));

        let mut prior_output_alias = cyclic_processor_fixture(&install, true);
        prior_output_alias["data"]["A_ALIAS"] =
            serde_json::json!({"client":"[Example:generated-a:1.0]"});
        prior_output_alias["processors"][0]["args"] = serde_json::json!(["{A}"]);
        prior_output_alias["processors"][1]["args"] = serde_json::json!(["{A_ALIAS}", "{B}"]);
        assert!(matches!(
            bind_modern_fixture_with_entries(&record, &version, &prior_output_alias, &[]),
            Err(ForgeInstallerError::PortablePathAlias)
                | Err(ForgeInstallerError::ForgeProcessorPortableAlias)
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
        let parsed_version = serde_json::from_value(version.clone()).unwrap();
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
            super::bind_forge_processor_plan(
                &[],
                &record,
                &parsed_version,
                &too_many_data,
                &mut Vec::new(),
                &[]
            ),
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
            super::bind_forge_processor_plan(
                &[],
                &record,
                &parsed_version,
                &too_many_outputs,
                &mut Vec::new(),
                &[]
            ),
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
            super::bind_forge_processor_plan(
                &[],
                &record,
                &parsed_version,
                &too_many_args,
                &mut Vec::new(),
                &[]
            ),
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
        let cases: [(&str, Vec<u8>, fn(&ForgeInstallerError) -> bool); 9] = [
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
                "undeclared artifact",
                zip_with_entries(&[
                    ("version.json", declared),
                    ("maven/example/other/1.0/other-1.0.jar", b"undeclared"),
                ]),
                |error| {
                    matches!(
                        error,
                        ForgeInstallerError::UndeclaredEmbeddedArtifact { .. }
                    )
                },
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

    fn srg_forge_client_fixture() -> (LoaderBuildRecord, serde_json::Value, serde_json::Value) {
        // Official 36.2.34 identities, client recipe and hashes; unrelated libraries
        // and tool classpaths are omitted from this binding-only fixture.
        let mut fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/forge-1.16.5-36.2.34.json"
        ))
        .unwrap();
        (
            binding_record(
                LoaderComponentId::Forge,
                LoaderInstallStrategy::ForgeModern,
                "1.16.5",
                "36.2.34",
            ),
            fixture["version"].take(),
            fixture["install"].take(),
        )
    }

    fn official_forge_client_fixture() -> (LoaderBuildRecord, serde_json::Value, serde_json::Value)
    {
        let record = binding_record(
            LoaderComponentId::Forge,
            LoaderInstallStrategy::ForgeModern,
            "1.20.1",
            "47.4.10",
        );
        // Client declarations from official 47.4.10; unrelated download libraries
        // and server-only processors are omitted from this bounded binding fixture.
        let version = serde_json::json!({
            "id":"1.20.1-forge-47.4.10", "inheritsFrom":"1.20.1", "type":"release",
            "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher", "logging":{}, "libraries":[],
            "arguments":{"game":["--launchTarget","forgeclient","--fml.forgeVersion","47.4.10","--fml.mcVersion","1.20.1","--fml.forgeGroup","net.minecraftforge","--fml.mcpVersion","20230612.114412"]}
        });
        let install = serde_json::json!({
            "spec":1,"profile":"forge","version":"1.20.1-forge-47.4.10","minecraft":"1.20.1","path":null,
            "libraries":[
                {"name":"net.minecraftforge:forge:1.20.1-47.4.10:universal","sha1":"41747347bacead85302e07082073fb46c2f69361"},
                {"name":"net.minecraftforge:installertools:1.4.1","sha1":"e28bc43bc9bef8a1620460938effc5b12684d825"},
                {"name":"net.minecraftforge:jarsplitter:1.1.4","sha1":"57ce2d6564c1176b23a911ef57127ff3c45bffb3"},
                {"name":"net.minecraftforge:ForgeAutoRenamingTool:0.1.22:all","sha1":"0b337aca253a6fe63f9c39d4e6272ca1b2e7cfd8"},
                {"name":"net.minecraftforge:binarypatcher:1.1.1","sha1":"23176c4f9fd7a8db961dc0b2ec32ad97ab08513c"},
                {"name":"de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412@zip","sha1":"c7d29380ddb38becad7c0819b5b325e43bca23f0"}
            ],
            "data":{
                "MAPPINGS":{"client":"[de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412:mappings@txt]"},
                "MOJMAPS":{"client":"[net.minecraft:client:1.20.1-20230612.114412:mappings@txt]"},
                "MERGED_MAPPINGS":{"client":"[de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412:mappings-merged@txt]"},
                "BINPATCH":{"client":"/data/client.lzma"},
                "MC_SLIM":{"client":"[net.minecraft:client:1.20.1-20230612.114412:slim]"},
                "MC_SLIM_SHA":{"client":"'de86b035d2da0f78940796bb95c39a932ed84834'"},
                "MC_EXTRA":{"client":"[net.minecraft:client:1.20.1-20230612.114412:extra]"},
                "MC_EXTRA_SHA":{"client":"'8c5a95cbce940cfdb304376ae9fea47968d02587'"},
                "MC_SRG":{"client":"[net.minecraft:client:1.20.1-20230612.114412:srg]"},
                "PATCHED":{"client":"[net.minecraftforge:forge:1.20.1-47.4.10:client]"},
                "PATCHED_SHA":{"client":"'4d8a9a63dc16a45d7fc5c54c627234f601d0cc17'"},
                "MCP_VERSION":{"client":"'20230612.114412'"}
            },
            "processors":[
                {"jar":"net.minecraftforge:installertools:1.4.1","args":["--task","MCP_DATA","--input","[de.oceanlabs.mcp:mcp_config:1.20.1-20230612.114412@zip]","--output","{MAPPINGS}","--key","mappings"]},
                {"jar":"net.minecraftforge:installertools:1.4.1","args":["--task","DOWNLOAD_MOJMAPS","--version","1.20.1","--side","{SIDE}","--output","{MOJMAPS}"]},
                {"jar":"net.minecraftforge:installertools:1.4.1","args":["--task","MERGE_MAPPING","--left","{MAPPINGS}","--right","{MOJMAPS}","--output","{MERGED_MAPPINGS}","--classes","--reverse-right"]},
                {"jar":"net.minecraftforge:jarsplitter:1.1.4","sides":["client"],"args":["--input","{MINECRAFT_JAR}","--slim","{MC_SLIM}","--extra","{MC_EXTRA}","--srg","{MERGED_MAPPINGS}"],"outputs":{"{MC_SLIM}":"{MC_SLIM_SHA}","{MC_EXTRA}":"{MC_EXTRA_SHA}"}},
                {"jar":"net.minecraftforge:ForgeAutoRenamingTool:0.1.22:all","args":["--input","{MC_SLIM}","--output","{MC_SRG}","--names","{MERGED_MAPPINGS}","--ann-fix","--ids-fix","--src-fix","--record-fix"]},
                {"jar":"net.minecraftforge:binarypatcher:1.1.1","args":["--clean","{MC_SRG}","--output","{PATCHED}","--apply","{BINPATCH}"]}
            ]
        });
        (record, version, install)
    }

    fn official_neoforge_client_fixture()
    -> (LoaderBuildRecord, serde_json::Value, serde_json::Value) {
        let record = binding_record(
            LoaderComponentId::NeoForge,
            LoaderInstallStrategy::NeoForgeModern,
            "1.21.1",
            "21.1.252",
        );
        // Official 21.1.252 client declarations: path, outputs and hashes are absent.
        // Unrelated libraries, tool classpaths and server-only steps are omitted.
        let version = serde_json::json!({
            "id":"neoforge-21.1.252", "inheritsFrom":"1.21.1", "type":"release",
            "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher", "logging":{},
            "libraries":[{"name":"net.neoforged.fancymodloader:loader:4.0.44","downloads":{"artifact":{"path":"net/neoforged/fancymodloader/loader/4.0.44/loader-4.0.44.jar","sha1":"63433608b68302a442e3dba87880e54f42ea0583","size":505708,"url":"https://maven.neoforged.net/releases/net/neoforged/fancymodloader/loader/4.0.44/loader-4.0.44.jar"}}}],
            "arguments":{"game":["--fml.neoForgeVersion","21.1.252","--fml.fmlVersion","4.0.44","--fml.mcVersion","1.21.1","--fml.neoFormVersion","20240808.144430","--launchTarget","forgeclient"]}
        });
        let install = serde_json::json!({
            "spec":1,"profile":"NeoForge","version":"neoforge-21.1.252","minecraft":"1.21.1",
            "libraries":[
                {"name":"net.neoforged:neoforge:21.1.252:universal","downloads":{"artifact":{"path":"net/neoforged/neoforge/21.1.252/neoforge-21.1.252-universal.jar","sha1":"46e02e17d558bad6b67a5a2985f6b3aaf5870bf0","size":3551386,"url":"https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.252/neoforge-21.1.252-universal.jar"}}},
                {"name":"net.neoforged.installertools:installertools:2.1.2","downloads":{"artifact":{"path":"net/neoforged/installertools/installertools/2.1.2/installertools-2.1.2.jar","sha1":"72524c0362f812d8aa4cdb4c03e9b45e2b71ae3b","size":83543,"url":"https://maven.neoforged.net/releases/net/neoforged/installertools/installertools/2.1.2/installertools-2.1.2.jar"}}},
                {"name":"net.neoforged.installertools:jarsplitter:2.1.2","downloads":{"artifact":{"path":"net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar","sha1":"8a7916be0a0e589897beab7c839072631067e48e","size":7790,"url":"https://maven.neoforged.net/releases/net/neoforged/installertools/jarsplitter/2.1.2/jarsplitter-2.1.2.jar"}}},
                {"name":"net.neoforged:AutoRenamingTool:2.0.3:all","downloads":{"artifact":{"path":"net/neoforged/AutoRenamingTool/2.0.3/AutoRenamingTool-2.0.3-all.jar","sha1":"d9890c71b4366f886c2b1006782043a6a6816eb6","size":746919,"url":"https://maven.neoforged.net/releases/net/neoforged/AutoRenamingTool/2.0.3/AutoRenamingTool-2.0.3-all.jar"}}},
                {"name":"net.neoforged.installertools:binarypatcher:2.1.2:fatjar","downloads":{"artifact":{"path":"net/neoforged/installertools/binarypatcher/2.1.2/binarypatcher-2.1.2-fatjar.jar","sha1":"759b63ef393ed80418ec1ea4d233cd6152d02637","size":624217,"url":"https://maven.neoforged.net/releases/net/neoforged/installertools/binarypatcher/2.1.2/binarypatcher-2.1.2-fatjar.jar"}}},
                {"name":"net.neoforged:neoform:1.21.1-20240808.144430@zip","downloads":{"artifact":{"path":"net/neoforged/neoform/1.21.1-20240808.144430/neoform-1.21.1-20240808.144430.zip","sha1":"811e2bd86fa2cda2812e5e8e51d718ea8bd6d3f4","size":1683830,"url":"https://maven.neoforged.net/releases/net/neoforged/neoform/1.21.1-20240808.144430/neoform-1.21.1-20240808.144430.zip"}}}
            ],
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
        (record, version, install)
    }

    fn cyclic_processor_fixture(base: &serde_json::Value, close_cycle: bool) -> serde_json::Value {
        let mut install = base.clone();
        install["libraries"]
            .as_array_mut()
            .expect("installer libraries")
            .push(serde_json::json!({
                "name":"example:generated-b:1.0",
                "sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            }));
        install["data"] = serde_json::json!({
            "A": {"client":"[example:generated-a:1.0]"},
            "B": {"client":"[example:generated-b:1.0]"},
            "SHA_A": {"client":"'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"},
            "SHA_B": {"client":"'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'"}
        });
        install["processors"] = serde_json::json!([
            {
                "jar":"example:processor:1.0",
                "args":["{B}","{A}"],
                "outputs":{"{A}":"{SHA_A}"}
            },
            {
                "jar":"example:processor:1.0",
                "args": if close_cycle {serde_json::json!(["{A}","{B}"])} else {serde_json::json!(["{B}"])},
                "outputs":{"{B}":"{SHA_B}"}
            }
        ]);
        install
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
