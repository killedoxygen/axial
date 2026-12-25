use crate::download::{DownloadError, ExecutionDownloadFact};
use crate::known_good::KnownGoodInstallReceipt;
use crate::types::VersionSubjectKind;
use crate::version_meta::MinecraftVersionMeta;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ts_rs::TS;

pub type LoaderBuildId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub enum LoaderComponentId {
    #[serde(rename = "net.fabricmc.fabric-loader")]
    Fabric,
    #[serde(rename = "org.quiltmc.quilt-loader")]
    Quilt,
    #[serde(rename = "net.minecraftforge")]
    Forge,
    #[serde(rename = "net.neoforged")]
    NeoForge,
}

impl LoaderComponentId {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "net.fabricmc.fabric-loader" => Some(Self::Fabric),
            "org.quiltmc.quilt-loader" => Some(Self::Quilt),
            "net.minecraftforge" => Some(Self::Forge),
            "net.neoforged" => Some(Self::NeoForge),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fabric => "net.fabricmc.fabric-loader",
            Self::Quilt => "org.quiltmc.quilt-loader",
            Self::Forge => "net.minecraftforge",
            Self::NeoForge => "net.neoforged",
        }
    }

    pub fn short_key(self) -> &'static str {
        match self {
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::NeoForge => "neoforge",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderComponentRecord {
    pub id: LoaderComponentId,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LoaderTerm {
    Recommended,
    Latest,
    Snapshot,
    PreRelease,
    ReleaseCandidate,
    Beta,
    Alpha,
    Nightly,
    Dev,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default, TS,
)]
#[serde(rename_all = "snake_case")]
pub enum LoaderTermSource {
    ExplicitVersionLabel,
    ExplicitApiFlag,
    PromotionMarker,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
pub struct LoaderTermEvidence {
    pub term: LoaderTerm,
    #[serde(default)]
    pub source: LoaderTermSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
#[serde(rename_all = "snake_case")]
pub enum LoaderSelectionReason {
    Recommended,
    LatestStable,
    Stable,
    Latest,
    Unlabeled,
    LatestUnstable,
    Unstable,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
#[serde(rename_all = "snake_case")]
pub enum LoaderSelectionSource {
    ExplicitVersionLabel,
    ExplicitApiFlag,
    PromotionMarker,
    AbsenceOfRecommended,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
pub struct LoaderSelectionMeta {
    #[serde(default)]
    pub default_rank: i32,
    #[serde(default)]
    pub reason: LoaderSelectionReason,
    #[serde(default)]
    pub source: LoaderSelectionSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
pub struct LoaderBuildMetadata {
    #[serde(default)]
    pub terms: Vec<LoaderTerm>,
    #[serde(default)]
    pub evidence: Vec<LoaderTermEvidence>,
    #[serde(default)]
    pub selection: LoaderSelectionMeta,
    #[serde(default)]
    pub display_tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderGameVersion {
    #[serde(default = "minecraft_version_subject_kind")]
    pub subject_kind: VersionSubjectKind,
    pub id: String,
    #[serde(default)]
    pub release_time: String,
    #[serde(default)]
    pub minecraft_meta: MinecraftVersionMeta,
    #[serde(default)]
    pub lifecycle: crate::lifecycle::LifecycleMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_hint: Option<bool>,
}

fn minecraft_version_subject_kind() -> VersionSubjectKind {
    VersionSubjectKind::MinecraftVersion
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoaderAvailability {
    pub fresh: bool,
    pub stale: bool,
    pub cache_hit: bool,
    pub checked_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_success_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_failure_kind: Option<LoaderPreOperationFailureKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoaderCatalogState {
    pub availability: LoaderAvailability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderInstallStrategy {
    FabricProfile,
    QuiltProfile,
    ForgeModern,
    ForgeLegacyInstaller,
    ForgeEarliestLegacy,
    NeoForgeModern,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderArtifactKind {
    ProfileJson,
    InstallerJar,
    LegacyArchive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoaderInstallSource {
    ProfileJson { url: String },
    InstallerJar { url: String },
    LegacyArchive { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderInstallability {
    Installable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderBuildSubjectKind {
    LoaderBuild,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderBuildRecord {
    #[serde(default = "loader_build_subject_kind")]
    pub subject_kind: LoaderBuildSubjectKind,
    pub component_id: LoaderComponentId,
    pub component_name: String,
    pub build_id: LoaderBuildId,
    pub minecraft_version: String,
    pub loader_version: String,
    pub version_id: String,
    #[serde(default)]
    pub build_meta: LoaderBuildMetadata,
    pub strategy: LoaderInstallStrategy,
    pub artifact_kind: LoaderArtifactKind,
    pub installability: LoaderInstallability,
    pub install_source: LoaderInstallSource,
}

fn loader_build_subject_kind() -> LoaderBuildSubjectKind {
    LoaderBuildSubjectKind::LoaderBuild
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderVersionIndex {
    pub component_id: LoaderComponentId,
    pub builds: Vec<LoaderBuildRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedCatalog<T> {
    #[serde(default)]
    pub schema_version: u32,
    pub fetched_at_ms: i64,
    pub value: T,
}

pub const LOADER_CATALOG_SCHEMA_VERSION: u32 = 10;

pub(super) fn catalog_time_ms() -> i64 {
    time::UtcDateTime::now()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64
}

impl<T> CachedCatalog<T> {
    pub fn new(value: T) -> Self {
        Self {
            schema_version: LOADER_CATALOG_SCHEMA_VERSION,
            fetched_at_ms: catalog_time_ms(),
            value,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoaderInstallPlan {
    pub record: LoaderBuildRecord,
}

macro_rules! loader_failure_kinds {
    ($type_name:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $type_name {
            $($variant),+
        }

        impl $type_name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),+
                }
            }
        }
    };
}

loader_failure_kinds!(LoaderPreOperationFailureKind {
    InvalidMinecraftVersion => "invalid_minecraft_version",
    InvalidBuildId => "invalid_build_id",
    CatalogUnavailable => "catalog_unavailable",
    CatalogStale => "catalog_stale",
    BuildNotFound => "build_not_found",
    ProviderHttpFailure => "provider_http_failure",
    ProviderNetworkFailure => "provider_network_failure",
    ProviderRateLimited => "provider_rate_limited",
    ProviderResponseTooLarge => "provider_response_too_large",
    ProviderSchemaInvalid => "provider_schema_invalid",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderProviderFailureKind {
    Network,
    Timeout,
    HttpNotFound,
    HttpRateLimited,
    HttpServer,
    HttpStatus,
    ResponseTooLarge,
    SchemaInvalid,
}

impl LoaderProviderFailureKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::HttpNotFound => "http_not_found",
            Self::HttpRateLimited => "http_rate_limited",
            Self::HttpServer => "http_server",
            Self::HttpStatus => "http_status",
            Self::ResponseTooLarge => "response_too_large",
            Self::SchemaInvalid => "schema_invalid",
        }
    }
}

#[derive(Debug, Error)]
pub enum LoaderError {
    #[error("loader provider acquisition was cancelled")]
    Cancelled,
    #[error("invalid minecraft version")]
    InvalidMinecraftVersion,
    #[error("invalid loader build id")]
    InvalidBuildId,
    #[error("loader catalog is unavailable: {message}")]
    CatalogUnavailable {
        message: String,
        provider_failure_kind: Option<LoaderProviderFailureKind>,
        provider_status: Option<u16>,
    },
    #[error("loader catalog must be refreshed before selecting this build")]
    CatalogStale,
    #[error("selected loader build is not available in the upstream catalog: {0}")]
    BuildNotFound(String),
    #[error("loader artifact is not available: {0}")]
    ArtifactMissing(String),
    #[error("loader profile is invalid: {0}")]
    InvalidProfile(String),
    #[error("loader provider is unavailable: {kind:?}")]
    ProviderUnavailable {
        kind: LoaderProviderFailureKind,
        status: Option<u16>,
    },
    #[error("loader provider data is invalid: {kind:?}")]
    ProviderDataInvalid {
        kind: LoaderProviderFailureKind,
        status: Option<u16>,
    },
    #[error("loader install verification failed: {0}")]
    Verify(String),
    #[error("loader processor failed: {0}")]
    ProcessorFailed(String),
    #[error("loader install execution failed: {0}")]
    InstallExecutionFailed(String),
    #[error("base Minecraft install failed: {error}")]
    BaseInstallFailed {
        error: Box<DownloadError>,
        facts: Vec<ExecutionDownloadFact>,
    },
    #[error("loader artifact download failed")]
    ArtifactDownloadFailed { facts: Vec<ExecutionDownloadFact> },
    #[error("parse failed: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("io failed: {0}")]
    Io(#[from] std::io::Error),
}

/// A loader on its Minecraft version; each is an installed version of its own.
#[derive(Debug)]
pub struct LoaderInstall {
    pub base: KnownGoodInstallReceipt,
    pub loader: KnownGoodInstallReceipt,
}

impl LoaderError {
    /// A name for logs. The error's own text can hold paths and addresses.
    pub fn category(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::InvalidMinecraftVersion => "invalid_minecraft_version",
            Self::InvalidBuildId => "invalid_build_id",
            Self::CatalogUnavailable { .. } => "catalog_unavailable",
            Self::CatalogStale => "catalog_stale",
            Self::BuildNotFound(_) => "build_not_found",
            Self::ArtifactMissing(_) => "artifact_missing",
            Self::InvalidProfile(_) => "invalid_profile",
            Self::ProviderUnavailable { .. } => "provider_unavailable",
            Self::ProviderDataInvalid { .. } => "provider_data_invalid",
            Self::Verify(_) => "verify_failed",
            Self::ProcessorFailed(_) => "processor_failed",
            Self::InstallExecutionFailed(_) => "install_execution_failed",
            Self::BaseInstallFailed { .. } => "base_install_failed",
            Self::ArtifactDownloadFailed { .. } => "artifact_download",
            Self::Parse(_) => "parse_failed",
            Self::Io(_) => "file_operation",
        }
    }

    pub fn pre_operation_failure_kind(&self) -> Option<LoaderPreOperationFailureKind> {
        match self {
            Self::CatalogUnavailable {
                provider_failure_kind: Some(kind),
                ..
            } => Some(provider_pre_operation_failure_kind(*kind)),
            Self::CatalogUnavailable { .. } => {
                Some(LoaderPreOperationFailureKind::CatalogUnavailable)
            }
            Self::CatalogStale => Some(LoaderPreOperationFailureKind::CatalogStale),
            Self::BuildNotFound(_) => Some(LoaderPreOperationFailureKind::BuildNotFound),
            Self::InvalidMinecraftVersion => {
                Some(LoaderPreOperationFailureKind::InvalidMinecraftVersion)
            }
            Self::InvalidBuildId => Some(LoaderPreOperationFailureKind::InvalidBuildId),
            _ => None,
        }
    }

    pub fn availability_failure_kind(&self) -> Option<LoaderPreOperationFailureKind> {
        self.pre_operation_failure_kind().or_else(|| match self {
            Self::ArtifactMissing(_) => Some(LoaderPreOperationFailureKind::ProviderHttpFailure),
            Self::ProviderUnavailable { kind, .. } | Self::ProviderDataInvalid { kind, .. } => {
                Some(provider_pre_operation_failure_kind(*kind))
            }
            _ => None,
        })
    }

    pub fn provider_failure_kind(&self) -> Option<LoaderProviderFailureKind> {
        match self {
            Self::CatalogUnavailable {
                provider_failure_kind,
                ..
            } => *provider_failure_kind,
            Self::ProviderUnavailable { kind, .. } | Self::ProviderDataInvalid { kind, .. } => {
                Some(*kind)
            }
            _ => None,
        }
    }

    pub fn provider_status(&self) -> Option<u16> {
        match self {
            Self::CatalogUnavailable {
                provider_status, ..
            } => *provider_status,
            Self::ProviderUnavailable { status, .. } | Self::ProviderDataInvalid { status, .. } => {
                *status
            }
            _ => None,
        }
    }
}

fn provider_pre_operation_failure_kind(
    kind: LoaderProviderFailureKind,
) -> LoaderPreOperationFailureKind {
    match kind {
        LoaderProviderFailureKind::Timeout | LoaderProviderFailureKind::Network => {
            LoaderPreOperationFailureKind::ProviderNetworkFailure
        }
        LoaderProviderFailureKind::HttpRateLimited => {
            LoaderPreOperationFailureKind::ProviderRateLimited
        }
        LoaderProviderFailureKind::HttpServer
        | LoaderProviderFailureKind::HttpStatus
        | LoaderProviderFailureKind::HttpNotFound => {
            LoaderPreOperationFailureKind::ProviderHttpFailure
        }
        LoaderProviderFailureKind::ResponseTooLarge => {
            LoaderPreOperationFailureKind::ProviderResponseTooLarge
        }
        LoaderProviderFailureKind::SchemaInvalid => {
            LoaderPreOperationFailureKind::ProviderSchemaInvalid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LoaderComponentId, LoaderGameVersion};

    #[test]
    fn component_parser_accepts_only_canonical_ids() {
        assert_eq!(
            LoaderComponentId::parse("net.fabricmc.fabric-loader"),
            Some(LoaderComponentId::Fabric)
        );
        for alias in ["fabric", "quilt", "forge", "neoforge"] {
            assert_eq!(LoaderComponentId::parse(alias), None, "{alias}");
        }
    }

    #[test]
    fn loader_game_version_defaults_lifecycle_when_missing() {
        let version: LoaderGameVersion = serde_json::from_str(
            r#"{
                "id": "1.20.4"
            }"#,
        )
        .expect("loader game version should deserialize");

        assert_eq!(version.id, "1.20.4");
        assert_eq!(version.lifecycle.default_rank, 0);
        assert_eq!(
            version.subject_kind,
            crate::types::VersionSubjectKind::MinecraftVersion
        );
    }

    #[test]
    fn loader_game_version_serializes_stable_hint_for_catalog_cache() {
        let version = LoaderGameVersion {
            subject_kind: crate::types::VersionSubjectKind::MinecraftVersion,
            id: "26.2".to_string(),
            release_time: String::new(),
            minecraft_meta: crate::version_meta::MinecraftVersionMeta::default(),
            lifecycle: crate::lifecycle::LifecycleMeta::default(),
            stable_hint: Some(false),
        };

        let encoded = serde_json::to_string(&version).expect("serialize loader game version");
        assert!(encoded.contains("\"stable_hint\":false"));

        let decoded: LoaderGameVersion =
            serde_json::from_str(&encoded).expect("deserialize loader game version");
        assert_eq!(decoded.stable_hint, Some(false));
    }
}
