use crate::{
    content::{install::MutationError, packs::PackError},
    settings::InstanceSettings,
};
use axial_fs::FileTrouble;
use axial_minecraft::runtime::{RuntimeOverride, parse_runtime_override};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(try_from = "String", into = "String")]
#[ts(type = "string")]
pub struct InstanceId(String);

impl InstanceId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for InstanceId {
    fn default() -> Self {
        Self::new()
    }
}

impl FromStr for InstanceId {
    type Err = InstanceError;
    fn from_str(value: &str) -> InstanceResult<Self> {
        let parsed = uuid::Uuid::parse_str(value).map_err(|_| InstanceError::InvalidId)?;
        if parsed.is_nil() || parsed.to_string() != value {
            return Err(InstanceError::InvalidId);
        }
        Ok(Self(value.to_owned()))
    }
}

impl TryFrom<String> for InstanceId {
    type Error = InstanceError;
    fn try_from(value: String) -> InstanceResult<Self> {
        value.parse()
    }
}

impl From<InstanceId> for String {
    fn from(value: InstanceId) -> Self {
        value.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

/// Its fields stay flat in JSON. An update must name the revision that it
/// changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Instance {
    pub id: InstanceId,
    pub name: String,
    pub version_id: String,
    pub created_at: String,
    pub last_played_at: String,
    /// Chooses the land of its page.
    pub art_seed: u32,
    /// The colour of its tile. The registry gives one to an instance that comes without.
    pub tone: Option<u8>,
    #[serde(flatten)]
    pub settings: InstanceSettings,
    pub icon: String,
    pub loader_key: String,
    pub minecraft_version: String,
    pub revision: u64,
}

impl Instance {
    pub fn loader_label(&self) -> &'static str {
        match self.loader_key.as_str() {
            "fabric" => "Fabric",
            "quilt" => "Quilt",
            "forge" => "Forge",
            "neoforge" => "NeoForge",
            _ => "Vanilla",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JavaSelection {
    Inherited,
    Component { component: String },
    Custom,
}

impl JavaSelection {
    pub(super) fn of(java_path: &str) -> Self {
        match parse_runtime_override(java_path) {
            RuntimeOverride::None => Self::Inherited,
            RuntimeOverride::Component(component) => Self::Component { component },
            RuntimeOverride::ExecutablePath(_) => Self::Custom,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct EnrichedInstance {
    /// Without the path of its Java.
    #[serde(flatten)]
    pub instance: Instance,
    pub java_selection: JavaSelection,
    pub version_display: InstanceVersionDisplay,
    pub launch_action: InstanceLaunchAction,
    pub install_target: Option<crate::install::model::InstallItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstanceVersionDisplay {
    pub loader_key: String,
    pub loader_label: String,
    pub minecraft_label: String,
    pub loader_version_label: String,
    pub loader_detail_label: String,
    pub summary_label: String,
    pub supports_mods: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstanceLaunchAction {
    pub quick_play: bool,
    pub state_id: &'static str,
    pub label: &'static str,
    pub primary_action: LaunchPrimaryAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPrimaryAction {
    Launch,
    Install,
}

/// The folder of an instance has the name of its ID. What else identifies a folder on a
/// disk changes when a player copies it, restores a backup or only starts the computer
/// again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceRecord {
    pub instance: Instance,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct InstancePatch {
    pub name: Option<String>,
    pub max_memory_mb: Option<i32>,
    pub min_memory_mb: Option<i32>,
    pub java_path: Option<String>,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub jvm_preset: Option<String>,
    pub performance_mode: Option<String>,
    pub extra_jvm_args: Option<String>,
    pub auto_optimize: Option<bool>,
    pub icon: Option<String>,
}

impl InstancePatch {
    pub(crate) fn apply(self, instance: &mut Instance) -> InstanceResult<()> {
        if let Some(name) = self.name {
            instance.name = validate_name(&name)?;
        }
        if let Some(value) = self.icon {
            validate_label(&value, 1024)?;
            instance.icon = value;
        }
        macro_rules! assign { ($($field:ident),+ $(,)?) => { $(if let Some(value) = self.$field { instance.settings.$field = value; })+ }; }
        assign!(
            max_memory_mb,
            min_memory_mb,
            java_path,
            window_width,
            window_height,
            jvm_preset,
            performance_mode,
            extra_jvm_args,
            auto_optimize
        );
        instance
            .settings
            .validate()
            .map_err(|_| InstanceError::InvalidSettings)?;
        Ok(())
    }
}

pub(crate) fn validate_name(value: &str) -> InstanceResult<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 128 || value.chars().any(char::is_control) {
        return Err(InstanceError::InvalidName);
    }
    Ok(value.to_owned())
}

pub(crate) fn validate_label(value: &str, max_bytes: usize) -> InstanceResult<()> {
    if value.len() > max_bytes || value.chars().any(char::is_control) {
        return Err(InstanceError::InvalidInput);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("The instance identity is invalid.")]
    InvalidId,
    #[error("Enter an instance name between 1 and 128 characters.")]
    InvalidName,
    #[error("The instance request is invalid.")]
    InvalidInput,
    #[error("The instance settings are invalid.")]
    InvalidSettings,
    #[error("The instance was not found.")]
    NotFound,
    #[error("The instance changed meanwhile. Try again.")]
    Conflict,
    #[error("An instance with this name already exists.")]
    NameConflict,
    #[error("The instance is in use. Close its game or wait for the current change to finish.")]
    Busy,
    #[error(
        "Axial can't open its own folder. Check that its disk is connected, then restart Axial."
    )]
    LibraryUnavailable,
    #[error(transparent)]
    Files(#[from] FileTrouble),
    #[error("\"{0}\" only points to another place. Move it out of the instance, then try again.")]
    NotCopyable(String),
    #[error("An earlier change to this instance isn't finished. Restart Axial to finish it.")]
    SettlementRequired,
    #[error("The application is shutting down.")]
    Closed,
    #[error("The instance operation was cancelled.")]
    Cancelled,
    #[error("This version is unavailable. Choose another one.")]
    VersionUnavailable,
    #[error("The selected content is unavailable. Try again.")]
    SetupUnavailable,
    #[error("{}", .0.trouble())]
    Storage(#[source] crate::storage::StorageError),
    #[error(transparent)]
    Content(#[from] MutationError),
}

impl From<PackError> for InstanceError {
    fn from(error: PackError) -> Self {
        Self::Content(error.into())
    }
}

impl From<std::io::Error> for InstanceError {
    fn from(error: std::io::Error) -> Self {
        Self::Files(error.into())
    }
}

impl From<crate::storage::StorageError> for InstanceError {
    fn from(value: crate::storage::StorageError) -> Self {
        Self::Storage(value)
    }
}

impl From<crate::storage::rusqlite::Error> for InstanceError {
    fn from(value: crate::storage::rusqlite::Error) -> Self {
        Self::Storage(value.into())
    }
}

pub type InstanceResult<T> = Result<T, InstanceError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_rejects_names_paths_and_noncanonical_values() {
        for raw in [
            "Survival",
            "../mods",
            "/tmp/world",
            "00000000-0000-0000-0000-000000000000",
            "8F1D4319-DAD9-4E5A-880E-CC7F1E367DF7",
        ] {
            assert!(raw.parse::<InstanceId>().is_err());
            assert!(serde_json::from_value::<InstanceId>(serde_json::json!(raw)).is_err());
        }
        let id = InstanceId::new();
        assert_eq!(id.as_str().parse::<InstanceId>().unwrap(), id);
    }

    #[test]
    fn names_are_labels_and_need_not_be_directory_names() {
        assert_eq!(
            validate_name("  Weekend / friends  ").unwrap(),
            "Weekend / friends"
        );
        assert!(validate_name(" \n ").is_err());
        assert!(validate_name("world\0name").is_err());
    }
}
