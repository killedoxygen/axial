use crate::download::DownloadError;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
pub struct LoaderSelectionMeta {
    #[serde(default)]
    pub default_rank: i32,
    #[serde(default)]
    pub reason: LoaderSelectionReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
pub struct LoaderBuildMetadata {
    #[serde(default)]
    pub terms: Vec<LoaderTerm>,
    #[serde(default)]
    pub selection: LoaderSelectionMeta,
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
    pub channel: crate::lifecycle::LifecycleChannel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_hint: Option<bool>,
}

fn minecraft_version_subject_kind() -> VersionSubjectKind {
    VersionSubjectKind::MinecraftVersion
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

#[derive(Debug, Error)]
pub enum LoaderError {
    #[error("invalid minecraft version")]
    InvalidMinecraftVersion,
    #[error("invalid loader build id")]
    InvalidBuildId,
    #[error("selected loader build is not available in the upstream catalog: {0}")]
    BuildNotFound(String),
    #[error("loader profile is invalid: {0}")]
    InvalidProfile(String),
    #[error("loader provider is unavailable: {0:?}")]
    ProviderUnavailable(LoaderProviderFailureKind),
    #[error("loader provider data is invalid: {0:?}")]
    ProviderDataInvalid(LoaderProviderFailureKind),
    #[error("loader processor failed: {0}")]
    ProcessorFailed(String),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("parse failed: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("io failed: {0}")]
    Io(#[from] std::io::Error),
}

impl LoaderError {
    /// A name for logs. The error's own text can hold paths and addresses.
    pub fn category(&self) -> &'static str {
        match self {
            Self::InvalidMinecraftVersion => "invalid_minecraft_version",
            Self::InvalidBuildId => "invalid_build_id",
            Self::BuildNotFound(_) => "build_not_found",
            Self::InvalidProfile(_) => "invalid_profile",
            Self::ProviderUnavailable(_) => "provider_unavailable",
            Self::ProviderDataInvalid(_) => "provider_data_invalid",
            Self::ProcessorFailed(_) => "processor_failed",
            Self::Download(DownloadError::Fetch(_)) => "request",
            Self::Download(DownloadError::Metadata(_)) => "metadata",
            Self::Download(DownloadError::JavaUnavailable { .. }) => "java_unavailable",
            Self::Parse(_) => "parse_failed",
            Self::Download(DownloadError::File(_)) | Self::Io(_) => "file_operation",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LoaderComponentId;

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
}
