use super::*;
use axial_fs::FileTrouble;

pub(in crate::launch) fn install_read_error(error: InstallError) -> LaunchError {
    match error {
        InstallError::NotReady
        | InstallError::ClientJarMissing
        | InstallError::ClientJarCorrupt
        | InstallError::VersionJsonMissing
        | InstallError::LibrariesMissing
        | InstallError::LibrariesCorrupt
        | InstallError::AssetIndexMissing
        | InstallError::AssetIndexCorrupt => LaunchError::InstallUnavailable,
        InstallError::Files(trouble) => LaunchError::Files(trouble),
        InstallError::Busy => LaunchError::InstanceBusy,
        InstallError::AtCapacity => LaunchError::AtCapacity,
        InstallError::Closed => LaunchError::Closed,
        _ => LaunchError::LibraryUnavailable,
    }
}

pub(super) fn game_libraries_error(
    error: crate::install::artifacts::GameLibrariesError,
) -> LaunchError {
    use crate::install::artifacts::GameLibrariesError;

    match error {
        GameLibrariesError::Install(error) => install_read_error(error),
        GameLibrariesError::Physical(error) => physical_work_error(error),
    }
}

pub(in crate::launch) fn physical_work_error(
    error: axial_resource::PhysicalWorkError,
) -> LaunchError {
    use axial_resource::PhysicalWorkError;
    match error {
        PhysicalWorkError::Closed => LaunchError::Closed,
        PhysicalWorkError::Cancelled => LaunchError::Cancelled,
        PhysicalWorkError::ScratchLimit
        | PhysicalWorkError::WorkerLimit
        | PhysicalWorkError::Unavailable => LaunchError::AtCapacity,
        PhysicalWorkError::TaskStopped => LaunchError::PreparationFailed,
    }
}

pub(super) fn instance_error(error: InstanceError) -> LaunchError {
    match error {
        InstanceError::NotFound => LaunchError::InstanceNotFound,
        InstanceError::Busy => LaunchError::InstanceBusy,
        InstanceError::LibraryUnavailable => LaunchError::LibraryUnavailable,
        InstanceError::Files(trouble) => LaunchError::Files(trouble),
        InstanceError::Storage(error) => LaunchError::Files(error.trouble()),
        InstanceError::Closed => LaunchError::Closed,
        _ => LaunchError::InstanceChanged,
    }
}

pub(super) fn session_error(error: SessionError) -> LaunchError {
    match error {
        SessionError::Busy => LaunchError::InstanceBusy,
        SessionError::Closing => LaunchError::Closed,
        SessionError::AtCapacity => LaunchError::AtCapacity,
        SessionError::NotFound => LaunchError::PreparationFailed,
        SessionError::Unrecorded(trouble) => LaunchError::Files(trouble),
    }
}

/// Only bounded domain text can cross the transport boundary.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LaunchError {
    #[error("The launch request is invalid.")]
    InvalidRequest,
    #[error("The launch intent identity is invalid.")]
    InvalidIntent,
    #[error("This launch intent already belongs to a different request.")]
    IntentConflict,
    #[error("The launch request capacity is full. Wait for accepted work to finish.")]
    AtCapacity,
    #[error("Enter a username between 3 and 16 letters, numbers or underscores.")]
    InvalidUsername,
    #[error("The requested memory bounds are invalid.")]
    InvalidMemory,
    #[error("The instance was not found.")]
    InstanceNotFound,
    #[error("Axial is still busy with another change. Wait until it is done.")]
    InstanceBusy,
    #[error("The instance changed while launch was being prepared. Try again.")]
    InstanceChanged,
    #[error("The selected account changed while launch was being prepared. Try again.")]
    AccountChanged,
    #[error("Select an account before launching.")]
    AccountUnavailable,
    #[error("Online launch requires a verified Minecraft Java account. Sign in again.")]
    OnlineAccountUnavailable,
    #[error(
        "Axial can't open its own folder. Check that its disk is connected, then restart Axial."
    )]
    LibraryUnavailable,
    #[error("This version isn't installed completely. Use Install on the instance.")]
    InstallUnavailable,
    #[error("The selected Java runtime could not be verified. Check Java settings.")]
    RuntimeUnavailable,
    #[error("The launch settings changed while launch was being prepared. Try again.")]
    SettingsChanged,
    #[error("A mod in this instance looks dangerous, so Axial did not start the game.")]
    DangerousMods,
    #[error(
        "The game couldn't be started with these settings. Check the instance's Java arguments."
    )]
    PlanRejected,
    #[error(
        "This JVM preset doesn't work with this Minecraft version or Java. Choose Automatic in the instance's settings."
    )]
    IncompatiblePreset,
    #[error(
        "The JVM preset for all instances doesn't work with this Minecraft version or Java. Choose Automatic in Settings under Launching."
    )]
    IncompatibleGlobalPreset,
    #[error("Launch was cancelled before a game process was started.")]
    Cancelled,
    #[error("Launches are unavailable while the application is shutting down.")]
    Closed,
    #[error("The game couldn't be prepared. Try again.")]
    PreparationFailed,
    #[error("{0}")]
    #[serde(untagged)]
    #[ts(skip)]
    RuntimeFailure(#[serde(serialize_with = "serialize_runtime_failure")] JavaDiscoveryError),
    #[error(transparent)]
    #[serde(untagged)]
    #[ts(skip)]
    Files(#[serde(serialize_with = "serialize_files")] FileTrouble),
}

pub(super) fn serialize_runtime_failure<S: serde::Serializer>(
    _: &JavaDiscoveryError,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    // The public code stays fixed.
    LaunchError::RuntimeUnavailable.serialize(serializer)
}

fn serialize_files<S: serde::Serializer>(
    _: &FileTrouble,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    LaunchError::PreparationFailed.serialize(serializer)
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct LaunchErrorResponse {
    pub error: String,
    pub code: LaunchError,
}

impl From<LaunchError> for LaunchErrorResponse {
    fn from(code: LaunchError) -> Self {
        Self {
            error: code.to_string(),
            code,
        }
    }
}
