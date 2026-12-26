mod asset_index;
#[cfg(test)]
mod test_fs;
#[cfg(test)]
mod test_server;
#[cfg(test)]
pub(crate) use test_fs::test_temp_root;

pub mod download;
pub mod fetch;
pub mod files;
pub mod launch;
pub mod lifecycle;
pub mod loaders;
mod managed;
pub mod portable_path;
pub mod process;

pub mod managed_path {
    #[cfg(feature = "test-support")]
    pub use crate::managed::fs::ManagedLibraryTestAuthority;
    pub use crate::managed::fs::{
        ManagedInputRevision, ManagedLibraryBinding, ManagedLibraryFile, ManagedLibraryFileBatch,
        ManagedLibraryOperation, ManagedLibraryRoot, ManagedLibraryWitness, ManagedNativeDirectory,
        ManagedNativePublicationFailure, ManagedTreeCopyFailure, ManagedTreeCopyLimits,
        ManagedTreeCopyOutcome, ManagedTreeDirectory, ManagedTreeOperation, ManagedTreeRoot,
        ManagedWorkspace, PublishedUse,
    };
}
pub mod manifest;
pub mod paths;
pub mod rules;
pub mod runtime;
pub mod types;
pub mod version_meta;

pub use asset_index::{LegacyAssetFile, LegacyAssetLayout, LegacyAssets, legacy_assets};
pub use download::{DownloadError, DownloadProgress, Downloader, InstalledFiles, Progress};
pub use launch::{
    JavaVersion, LaunchVars, ResolvedLibrary, VersionJson, build_classpath,
    effective_java_version_for, java_component_for_major, java_major_for_component, offline_uuid,
    resolve_arguments, resolve_libraries,
};
pub use lifecycle::LifecycleChannel;
pub use loaders::{
    LOADER_CATALOG_SCHEMA_VERSION, LoaderArtifactKind, LoaderAvailability, LoaderBuildId,
    LoaderBuildMetadata, LoaderBuildRecord, LoaderBuildSubjectKind, LoaderCatalogState,
    LoaderComponentId, LoaderComponentRecord, LoaderError, LoaderGameVersion, LoaderInstall,
    LoaderInstallStrategy, LoaderInstallability, LoaderPreOperationFailureKind,
    LoaderProviderFailureKind, LoaderSelectionMeta, LoaderSelectionReason, LoaderSelectionSource,
    LoaderTerm, LoaderTermEvidence, LoaderTermSource, LoaderVersionIndex,
    MaterializedLoaderProfile, build_id_for, fetch_components, installed_version_id_for,
    is_canonical_installed_loader_id, loader_components, parse_build_id,
    validate_materialized_loader_profile,
};
pub use manifest::{ManifestEntry, VersionManifest};
pub use paths::libraries_dir;
pub use rules::default_environment;
pub use runtime::{
    JavaArchitecture, JavaProbeError, JavaProbeReceipt, JavaRequirement, JavaRequirementRefusal,
    JavaRuntimeInfo, JavaRuntimeResult, ManagedRuntimeCache, ManagedRuntimeComponent,
    ManagedRuntimeLaunchReceipt, RuntimeId, RuntimeOverride, RuntimeSourceFailureKind,
    is_known_runtime_component, parse_runtime_override, preferred_runtime_component, probe_java,
};
pub use types::VersionSubjectKind;
pub use version_meta::{
    AnalyzedMinecraftVersion, MinecraftVersionMeta, ReleaseReference, analyze_minecraft_version,
    compare_version_like, enrich_loader_game_versions, manifest_release_entries,
    manifest_release_references,
};
