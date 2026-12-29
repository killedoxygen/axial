pub mod api;
mod compose;
mod forge_installer;
pub mod game_libraries;
pub mod index;
mod install;
mod processors;
pub(crate) mod providers;
pub mod types;

pub use api::{
    MaterializedLoaderProfile, build_id_for, installed_version_id_for,
    is_canonical_installed_loader_id, loader_components, parse_build_id,
    validate_materialized_loader_profile,
};
pub use index::{fetch_builds, fetch_components, fetch_supported_versions, resolve_build};
#[cfg(feature = "test-support")]
pub use index::{
    fetch_fabric_builds_for_test, fetch_fabric_game_versions_for_test, keep_builds_for_test,
    keep_supported_versions_for_test, resolve_fabric_build_for_test,
};
pub use install::LoaderInstall;
pub use types::{
    LOADER_CATALOG_SCHEMA_VERSION, LoaderArtifactKind, LoaderAvailability, LoaderBuildId,
    LoaderBuildMetadata, LoaderBuildRecord, LoaderBuildSubjectKind, LoaderCatalogState,
    LoaderComponentId, LoaderComponentRecord, LoaderError, LoaderGameVersion, LoaderInstallSource,
    LoaderInstallStrategy, LoaderInstallability, LoaderPreOperationFailureKind,
    LoaderProviderFailureKind, LoaderSelectionMeta, LoaderSelectionReason, LoaderSelectionSource,
    LoaderTerm, LoaderTermEvidence, LoaderTermSource, LoaderVersionIndex,
};

pub(crate) const MAX_VERSION_ID_BYTES: usize =
    crate::portable_path::MAX_PORTABLE_FILE_NAME_BYTES - ".json".len();
