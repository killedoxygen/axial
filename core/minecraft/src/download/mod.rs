mod asset_source;
mod assets;
pub mod checkpoints;
mod client;
mod facts;
mod install;
mod integrity;
mod libraries;
pub(crate) mod library_source;
mod model;
mod path_safety;
mod plan;
mod runtime;
pub(crate) mod space;
pub use space::{WriteBudget, has_install_space, is_storage_full};
#[cfg(feature = "test-support")]
mod test_support;
mod transfer;
mod transient_transfer;

pub(crate) use crate::asset_index::parse_asset_index;
pub use assets::materialize_virtual_assets;
pub use install::Downloader;
pub(crate) use install::{
    AuthenticatedVanillaInstallSources, PreparedManagedInstall, prepare_local_managed_install,
    publish_prepared_managed_install,
};
#[cfg(any(test, feature = "test-support"))]
pub use install::{
    publish_managed_install_fixture_for_test, publish_managed_install_fixture_with_client_for_test,
};
pub(crate) use libraries::download_installer_libraries_with_declarations_and_facts;
pub(crate) use libraries::{DownloadJob, ExactLibraryCacheAdmission, decode_sha1};
pub(crate) use libraries::{
    LibraryArtifactPlan, download_profile_retained_libraries_with_declarations_and_facts,
    library_artifact_plans_for,
};
pub use libraries::{
    LibraryVerificationIntegrity, LibraryVerificationPlan, library_verification_plans_for,
};
pub(crate) use model::ExactLibraryDownloadProof;
pub use model::{
    DownloadError, DownloadFileFailureClass, DownloadProgress, ExecutionDownloadFact,
    ExecutionDownloadFactKind, ExpectedIntegrity, LibraryPlanError, SelectedDownloadArtifactKind,
};
#[cfg(feature = "test-support")]
pub use test_support::InstallTestEndpoints;
pub(crate) use transfer::{AuthenticatedSelectedArtifactSource, acquire_processor_mappings};
#[cfg(test)]
pub(crate) use transfer::{TestProcessorMappingsTransport, acquire_test_processor_mappings};
pub use transient_transfer::{
    CreateOnlyTransferTarget, ExpectedTransferDigests, ManagedTransferAuthority,
    ManagedTransferTerminalAuthority, RetryPolicy, RetryPolicyError, SourceOnlyTransferTarget,
    TransferByteContract, TransferCancellation, TransferCancellationSender,
    TransferCleanupObligation, TransferCleanupResolution, TransferClient, TransferClientBuildError,
    TransferClientConfig, TransferClientConfigError, TransferContract, TransferContractError,
    TransferDigestAlgorithm, TransferDigestParseError, TransferFailureEvent, TransferFailureKind,
    TransferFailureReport, TransferOrigin, TransferOriginError, TransferOutcome,
    TransferPublicationObligation, TransferPublicationOutcome, TransferReport,
    TransferTargetCancelObligation, TransferTargetCancelOutcome, TransferTask, TransferTimeoutKind,
    TransferUnsettledObligation, VerifiedCreateOnly, VerifiedSource, VerifiedTransferDigests,
    VerifiedTransferDiscardObligation, VerifiedTransferDiscardOutcome, start_create_only_transfer,
    start_source_transfer, transfer_cancellation_channel,
};
pub(crate) use transient_transfer::{
    LocalTransferReader, copy_create_only_transfer, fail_create_only_transfer,
};

#[cfg(test)]
mod tests;
