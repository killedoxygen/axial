//! Private launch inputs and retained command authority. None are wire DTOs.

use crate::accounts::model::Account;
use crate::install::{queue::InstalledVersionReceipt, vanilla::PreparedNatives};
use axial_minecraft::managed_path::ManagedLibraryOperation;
use axial_minecraft::{JavaProbeReceipt, ManagedRuntimeLaunchReceipt, VersionBundleReadGuard};
use axial_resource::{PhysicalIoClass, PhysicalWorkParallelism, PhysicalWorkRequest};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
pub(crate) struct LaunchAuthContext {
    pub player_name: String,
    pub uuid: String,
    pub access_token: String,
    pub client_id: String,
    pub xuid: String,
    pub user_type: String,
}

/// Stands where the game expects a token, for a player without a sign-in.
pub(super) const NO_TOKEN: &str = "0";

impl LaunchAuthContext {
    pub(crate) fn offline(player_name: impl Into<String>) -> Self {
        let player_name = player_name.into();
        Self {
            uuid: axial_minecraft::offline_uuid(&player_name),
            player_name,
            access_token: NO_TOKEN.into(),
            client_id: String::new(),
            xuid: String::new(),
            user_type: "msa".into(),
        }
    }

    pub(super) fn player(account: Account, access_token: String) -> Self {
        Self {
            uuid: account.id.minecraft_uuid(),
            access_token,
            ..Self::offline(account.name)
        }
    }

    pub(super) fn is_offline(&self) -> bool {
        self.access_token == NO_TOKEN
            && self.client_id.is_empty()
            && self.xuid.is_empty()
            && self.uuid == axial_minecraft::offline_uuid(&self.player_name)
    }
}

impl fmt::Debug for LaunchAuthContext {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("LaunchAuthContext { identity: [redacted], credentials: [redacted] }")
    }
}

/// Values already selected by the settings/coordinator owner. The planner never
/// changes a saved or explicit override to make a launch succeed.
#[derive(Clone)]
pub(crate) struct LaunchOptions {
    pub delivery: Option<Arc<super::delivery::Prepared>>,
    pub min_memory_mb: Option<i32>,
    pub max_memory_mb: Option<i32>,
    pub resolution: Option<(u32, u32)>,
    pub extra_jvm_args: Vec<String>,
    /// An explicit preset, or empty for Automatic.
    pub jvm_preset: String,
    /// The mode's and preset's flags this exact runtime proved it applies.
    pub launcher_args: Vec<String>,
    pub defer_metadata_gc: bool,
    pub performance_mode: crate::settings::ConfigPerformanceMode,
    pub launcher_name: String,
    pub launcher_version: String,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            delivery: None,
            min_memory_mb: None,
            max_memory_mb: None,
            resolution: None,
            extra_jvm_args: Vec::new(),
            jvm_preset: String::new(),
            launcher_args: Vec::new(),
            defer_metadata_gc: false,
            performance_mode: crate::settings::ConfigPerformanceMode::Managed,
            launcher_name: "Axial".into(),
            launcher_version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

/// Constructed only by launch coordination after retaining the registered
/// instance lease and its library generation. Paths are projections of those
/// capabilities, never values deserialized from a launch request.
pub(crate) struct LaunchPlanRequest {
    pub quick_play: Option<super::quick_play::Target>,
    pub library_operation: ManagedLibraryOperation,
    pub library_dir: PathBuf,
    pub target_version_id: String,
    pub game_dir: PathBuf,
    pub auth: LaunchAuthContext,
    pub runtime: JavaProbeReceipt,
    pub managed_launch: Option<ManagedRuntimeLaunchReceipt>,
    /// Set when the runtime is newer than the one that the release names.
    pub newer: Option<super::newer::NewerJava>,
    pub settings: LaunchOptions,
    pub installed: InstalledVersionReceipt,
    pub version_guard: VersionBundleReadGuard,
    pub prepared_natives: Option<Arc<PreparedNatives>>,
    /// The verified legacy asset tree, when the installed index names one.
    pub game_assets: Option<PathBuf>,
}

/// There is no public constructor, deserializer, or raw command export. The
/// session retains this object through process and output settlement.
pub(crate) struct ValidatedLaunchCommand {
    pub(super) delivery: Option<super::delivery::Selection>,
    /// Options for changed classes only. The original ones look for their native libraries themselves.
    pub(super) natives: Vec<String>,
    pub(super) linked: Option<super::linking::Linked>,
    pub(super) start: Option<super::start::Start>,
    pub(super) quick_play: Option<super::quick_play::Target>,
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) library_operation: ManagedLibraryOperation,
    pub(super) library_dir: PathBuf,
    pub(super) version_guard: VersionBundleReadGuard,
    pub(super) installed: InstalledVersionReceipt,
    pub(super) prepared_natives: Option<Arc<PreparedNatives>>,
    pub(super) game_libraries: Option<super::libraries::Prepared>,
    pub(super) runtime: JavaProbeReceipt,
    pub(super) managed_launch: Option<ManagedRuntimeLaunchReceipt>,
    pub(super) newer: Option<super::newer::NewerJava>,
}

impl ValidatedLaunchCommand {
    pub(crate) fn program(&self) -> &Path {
        &self.program
    }
    pub(crate) fn args(&self) -> &[String] {
        &self.args
    }
    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The admission `revalidate` runs under: attached game libraries need
    /// their whole proof scratch before any worker starts.
    pub(crate) fn revalidation_request(&self) -> PhysicalWorkRequest {
        if self.game_libraries.is_some() {
            super::libraries::REVALIDATION
        } else {
            PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0)
        }
    }

    /// Fingerprints and retained capabilities only, under the caller's
    /// `revalidation_request` admission. Never starts Java.
    pub(crate) fn revalidate(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), LaunchPlanError> {
        self.library_operation
            .validate_read_projection(&self.library_dir)
            .map_err(|_| LaunchPlanError::LibraryChanged)?;
        self.version_guard
            .revalidate()
            .map_err(|_| LaunchPlanError::LibraryChanged)?;
        self.runtime
            .revalidate()
            .map_err(|_| LaunchPlanError::RuntimeChanged)?;
        if let Some(receipt) = &self.managed_launch {
            receipt
                .validate_program(&self.program)
                .map_err(|_| LaunchPlanError::RuntimeChanged)?;
        }
        self.installed
            .revalidate_code(workers)
            .map_err(|_| LaunchPlanError::ArtifactChanged)?;
        if let Some(natives) = &self.prepared_natives {
            natives
                .revalidate()
                .map_err(|_| LaunchPlanError::ArtifactChanged)?;
        }
        if let Some(libraries) = &self.game_libraries {
            libraries
                .revalidate(workers)
                .map_err(|_| LaunchPlanError::ArtifactChanged)?;
        }
        Ok(())
    }
}

impl fmt::Debug for ValidatedLaunchCommand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ValidatedLaunchCommand")
            .field("program", &"[private]")
            .field("arguments", &"[redacted]")
            .field("working_directory", &"[private]")
            .finish_non_exhaustive()
    }
}

/// Deliberately contains no raw paths, arguments, provider errors, or tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LaunchPlanError {
    #[error("The selected library changed. Refresh the instance before launching.")]
    LibraryChanged,
    #[error("Game files changed during preparation. Try launching again.")]
    ArtifactChanged,
    #[error("Native libraries have not been prepared. Finish installation before launching.")]
    NativesUnavailable,
    #[error("The selected Java runtime changed or is unavailable. Select a runtime again.")]
    RuntimeChanged,
    #[error("The selected Java runtime is incompatible with this version.")]
    RuntimeIncompatible,
    #[error("The selected account is not ready to launch.")]
    InvalidAccount,
    #[error("The launch memory settings are invalid.")]
    InvalidMemory,
    #[error("The game window dimensions are invalid.")]
    InvalidResolution,
    #[error("The custom JVM arguments are invalid. Check their quoting and values.")]
    InvalidJvmArguments,
    #[error(
        "Custom JVM arguments override launcher-managed memory, paths, agents, or entrypoints. Remove those arguments before launching."
    )]
    ReservedJvmArgument,
    #[error(
        "Experimental JVM options require UnlockExperimentalVMOptions before dependent arguments."
    )]
    JvmOptionOrdering,
    #[error("The selected JVM preset is incompatible with this Java runtime or game version.")]
    IncompatiblePreset,
    #[error("The installed launch command is invalid or contains unresolved variables.")]
    InvalidCommand,
}
