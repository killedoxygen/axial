//! Starts games. A request can't name a program, a path or an argument.

mod error;
mod installation;
mod intents;
#[cfg(test)]
mod tests;
mod warm;

use error::*;
pub use error::{LaunchError, LaunchErrorResponse};
pub(super) use error::{install_read_error, physical_work_error};
use installation::{Installation, Java, Preparing};
use intents::LaunchIntents;
pub use intents::{LaunchIntentView, LaunchRequest};

use crate::instances::model::{Instance, InstanceId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use ts_rs::TS;

use super::session::SessionSnapshot;
use super::{
    QuickPlay,
    model::{LaunchAuthContext, LaunchOptions, LaunchPlanRequest, NO_TOKEN},
    mods::ModSet,
    prepare::{Again, Memory, PreparedSession},
    session::{SessionError, SessionManager},
};
use crate::{
    accounts::{
        directory::AccountDirectory,
        model::{Account, AccountKind},
        session::AuthService,
    },
    files::ScopedDirectory,
    guard::Guard,
    install::queue::{InstallError, InstallQueue},
    instances::{
        directory::{InstanceDirectories, RegisteredInstance},
        model::InstanceError,
    },
    runtime::{
        discovery::RuntimeDiscovery,
        model::{JavaDiscoveryError, JavaProbeError},
    },
    settings::{EffectiveLaunchSettings, SettingsStore},
    tasks::{CancellationToken, TaskHandle, TaskOwner},
};

/// How long a start gives a new skin to reach Mojang.
const SKIN_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct LaunchCoordinator {
    pub(super) instances: InstanceDirectories,
    accounts: Arc<AccountDirectory>,
    pub(super) settings: Arc<SettingsStore>,
    pub(super) installs: InstallQueue,
    pub(super) runtimes: RuntimeDiscovery,
    auth: Arc<AuthService>,
    skins: Arc<crate::skins::ProfileMedia>,
    sessions: SessionManager,
    pub(super) tasks: TaskOwner,
    intents: LaunchIntents,
    /// Only one private copy of a game folder exists at a time.
    pub(super) bench: Arc<tokio::sync::Mutex<()>>,
    pub(crate) guard: Option<Guard>,
    telemetry: Option<Arc<crate::telemetry::Telemetry>>,
}

impl LaunchCoordinator {
    pub fn new(
        instances: InstanceDirectories,
        accounts: Arc<AccountDirectory>,
        settings: Arc<SettingsStore>,
        installs: InstallQueue,
        runtimes: RuntimeDiscovery,
        auth: Arc<AuthService>,
        skins: Arc<crate::skins::ProfileMedia>,
        sessions: SessionManager,
        tasks: TaskOwner,
    ) -> Self {
        Self {
            instances,
            accounts,
            settings,
            installs,
            runtimes,
            auth,
            skins,
            sessions,
            tasks,
            intents: LaunchIntents::default(),
            bench: Arc::default(),
            guard: None,
            telemetry: None,
        }
    }

    /// Without one, every mod may run.
    pub fn with_guard(mut self, guard: Guard) -> Self {
        self.guard = Some(guard);
        self
    }

    /// The mods of this game, if Java may read them.
    pub(super) async fn admitted_mods(
        &self,
        instance: &Instance,
        game: &ScopedDirectory,
    ) -> Result<Option<ModSet>, LaunchError> {
        let mods = ModSet::of(instance, game).await;
        let Some(guard) = &self.guard else {
            return Ok(mods);
        };
        let (admitted, refusal) = match &mods {
            Some(mods) => (
                Box::pin(guard.admits(&instance.id, mods)).await,
                LaunchError::DangerousMods,
            ),
            None if instance.loader_key == "vanilla" => return Ok(None),
            None => (
                guard.admits_unlisted(game).await,
                LaunchError::UncheckedMods,
            ),
        };
        match admitted {
            Ok(true) => Ok(mods),
            Ok(false) => Err(refusal),
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "The mods could not be looked at");
                Err(LaunchError::UncheckedMods)
            }
        }
    }

    pub fn with_telemetry(mut self, telemetry: Arc<crate::telemetry::Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn intent(&self, key: &str) -> Result<Option<LaunchIntentView>, LaunchError> {
        Ok(self.intents.get(key)?.map(|status| self.latest(status)))
    }

    fn latest(&self, status: LaunchIntentView) -> LaunchIntentView {
        match status {
            LaunchIntentView::Accepted { session } => LaunchIntentView::Accepted {
                session: self
                    .sessions
                    .snapshot_by_session_id(&session.session_id)
                    .unwrap_or(session),
            },
            status => status,
        }
    }

    pub async fn launch(&self, request: LaunchRequest) -> Result<SessionSnapshot, LaunchError> {
        let clock = super::reports::LaunchClock::received(request.client_started_at_ms);
        let (mut status, intent) = self.intents.reserve(&request)?;
        if let Some(intent) = intent {
            self.accept(request, clock, intent)?;
        }
        let settled = status
            .wait_for(|status| !matches!(status, LaunchIntentView::Preparing))
            .await
            .map_err(|_| LaunchError::PreparationFailed)?
            .clone();
        match self.latest(settled) {
            LaunchIntentView::Accepted { session } => Ok(session),
            LaunchIntentView::Rejected { code, .. } => Err(code),
            LaunchIntentView::Preparing => Err(LaunchError::PreparationFailed),
        }
    }

    /// Prepares and starts the game as a task of its own, which goes on without
    /// the request that asked for it.
    fn accept(
        &self,
        request: LaunchRequest,
        clock: super::reports::LaunchClock,
        intent: intents::Intent,
    ) -> Result<(), LaunchError> {
        let admitted = match self.instances.admit_to_play(&request.instance_id) {
            Ok(admitted) => admitted,
            Err(error) => {
                intent.settle(Err(instance_error(error)));
                return Ok(());
            }
        };
        let telemetry = super::session::LaunchAttemptTelemetry::begin(
            clock,
            self.telemetry.clone(),
            &admitted.record().loader_key,
        );
        let start = async move |this: Self, request: LaunchRequest, prepared| {
            let result = match prepared {
                Ok(prepared) => this.start(prepared, request).await,
                Err(error) => Err(error),
            };
            intent.settle(result);
        };
        self.prepare_owned(admitted, request, telemetry, None, start)
            .map(drop)
    }

    async fn start(
        &self,
        prepared: PreparedSession,
        request: LaunchRequest,
    ) -> Result<SessionSnapshot, LaunchError> {
        let (natives, target) = (prepared.natives(), request.quick_play.clone());
        let again = self.again(&prepared, request);
        let started = self.sessions.start(prepared, target, Some(again)).await;
        if started.is_err() {
            super::prepare::settle_natives(natives).await;
        }
        started.map_err(session_error)
    }

    fn again(&self, first: &PreparedSession, request: LaunchRequest) -> Again {
        let (this, admitted) = (self.clone(), first.instance.clone());
        let (telemetry, memory) = (first.telemetry.clone(), first.memory.clone());
        Box::new(move || {
            // The first start may have counted as played.
            let admitted = admitted.with_current_record().map_err(instance_error)?;
            this.prepare_owned(
                admitted,
                request,
                telemetry,
                Some(memory),
                async |_, _, prepared| prepared,
            )
        })
    }

    /// Prepares a game and hands it on, as a task of its own. The second start of a Play
    /// brings the memory of the first.
    fn prepare_owned<T, F>(
        &self,
        admitted: RegisteredInstance,
        request: LaunchRequest,
        telemetry: Arc<super::session::LaunchAttemptTelemetry>,
        memory: Option<Memory>,
        then: impl FnOnce(Self, LaunchRequest, Result<PreparedSession, LaunchError>) -> F
        + Send
        + 'static,
    ) -> Result<TaskHandle<T>, LaunchError>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send,
    {
        // The native libraries have to be removed even if a later step panics.
        let native_retention = Arc::new(Mutex::new(None));
        let retained = (admitted.clone(), native_retention.clone());
        let coordinator = self.clone();
        let task = self.tasks.try_spawn(retained, move |cancel| async move {
            let prepared = coordinator
                .prepare(
                    admitted,
                    &request,
                    &cancel,
                    &native_retention,
                    telemetry,
                    memory,
                )
                .await;
            if prepared.is_err() {
                let natives = native_retention
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone();
                super::prepare::settle_natives(natives).await;
            }
            then(coordinator, request, prepared).await
        });
        task.map_err(|error| match error {
            crate::tasks::SpawnError::Closed => LaunchError::Closed,
            _ => LaunchError::AtCapacity,
        })
    }

    pub(super) fn runtime_discovery(
        &self,
        settings: &EffectiveLaunchSettings,
        required: &axial_minecraft::JavaVersion,
    ) -> RuntimeDiscovery {
        use crate::settings::{ConfigJvmPreset, ConfigPerformanceMode};
        if settings.performance_mode == ConfigPerformanceMode::Managed
            && settings.jvm_preset == ConfigJvmPreset::Automatic
        {
            let major = u32::try_from(required.major_version).unwrap_or_default();
            let room = super::resources::room(settings);
            self.runtimes
                .with_probe_options(super::jvm::automatic_args(major, room))
        } else {
            self.runtimes.clone()
        }
    }

    /// Who plays, and the effective settings.
    fn capture(
        &self,
        instance: &crate::instances::model::Instance,
    ) -> Result<(Account, EffectiveLaunchSettings), LaunchError> {
        let account = self
            .accounts
            .selected()
            .map_err(|_| LaunchError::PreparationFailed)?
            .ok_or(LaunchError::NoAccount)?;
        let global = self
            .settings
            .current()
            .map_err(|_| LaunchError::SettingsChanged)?;
        let settings = instance
            .settings
            .effective(&global)
            .map_err(|_| LaunchError::PlanRejected)?;
        super::plan::split_extra_args(&settings.extra_jvm_args)
            .map_err(|_| LaunchError::PlanRejected)?;
        Ok((account, settings))
    }

    /// Prepares one launch. The account is read beside the files, the Java and
    /// the native libraries. All of these end before any result is used, so
    /// nothing goes on after a refusal. Whoever holds `native_retention` then
    /// removes the native libraries.
    #[allow(clippy::too_many_arguments)]
    async fn prepare(
        &self,
        admitted: RegisteredInstance,
        request: &LaunchRequest,
        cancellation: &CancellationToken,
        native_retention: &Mutex<Option<Arc<crate::install::vanilla::PreparedNatives>>>,
        telemetry: Arc<super::session::LaunchAttemptTelemetry>,
        memory: Option<Memory>,
    ) -> Result<PreparedSession, LaunchError> {
        let stages = super::reports::StageTimings::default();
        stages.record(telemetry.admission());
        let began = std::time::Instant::now();
        let host = super::resources::capture_host();
        let (account, mut effective) = self.capture(admitted.record())?;
        let account_id = account.id.clone();
        let instance = admitted.record().clone();
        if request
            .version_id
            .as_ref()
            .is_some_and(|version| version != &instance.version_id)
        {
            return Err(LaunchError::InstanceChanged);
        }
        let quick_play = request
            .quick_play
            .as_ref()
            .map(|target| target.prepare(admitted.game_directory()))
            .transpose()?;
        // Counts what every other running game has reserved, and reserves the
        // heap for this one in the same step.
        let work = axial_resource::process_physical_work();
        let memory = match memory {
            Some(memory) => {
                // Without this setting Play uses the original command.
                effective.auto_optimize = false;
                memory
            }
            None => {
                let mods = ModSet::count(&instance, admitted.game_directory()).await;
                super::resources::reserve_heap(&work, effective.heap, &host, mods)
            }
        };
        let mut options = launch_options(&effective, memory.heap)?;
        let library_operation = admitted
            .generation()
            .managed_library()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        let library_dir = admitted
            .generation()
            .read_projection()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        let game_dir = admitted
            .game_directory()
            .read_projection()
            .map_err(|_| LaunchError::InstanceChanged)?;
        stages.since("capture", "Settings and heap", began);
        let account = stages.time("account", "Account", self.signed_in(account, request));
        let preparing = Preparing {
            admitted: &admitted,
            settings: &effective,
            options: &options,
            library: &library_operation,
            library_dir: &library_dir,
            game_dir: &game_dir,
            stages: &stages,
            cancellation,
            natives: native_retention,
        };
        let (account, installation) = tokio::join!(account, Box::pin(self.installation(preparing)));
        let Installation {
            installed,
            java,
            game_assets,
        } = installation?;
        let Java {
            runtime,
            launcher_args,
            natives: prepared_natives,
        } = java;
        let (auth, secrets, credential_expires_at) = account?;
        options.launcher_args = launcher_args;
        options.defer_metadata_gc = instance.loader_key == "vanilla"
            && super::resources::has_startup_headroom(&host, work.activity().reserved_mib);
        if cancellation.is_cancelled() {
            return Err(LaunchError::Cancelled);
        }
        let command = stages
            .time(
                "plan",
                "Launch command",
                super::plan::build_admitted(
                    LaunchPlanRequest {
                        quick_play,
                        library_operation,
                        library_dir,
                        target_version_id: instance.minecraft_version.clone(),
                        game_dir,
                        auth,
                        runtime: runtime.probe,
                        managed_launch: runtime.managed,
                        installed,
                        prepared_natives,
                        game_assets,
                        settings: options,
                    },
                    &work,
                    cancellation,
                ),
            )
            .await?;
        let began = std::time::Instant::now();
        if super::resources::is_tight(&host, work.activity().reserved_mib) {
            self.installs.release_idle_preparations();
        }
        if cancellation.is_cancelled() {
            return Err(LaunchError::Cancelled);
        }
        let mut scenario = super::reports::LaunchProofScenario::default();
        scenario.performance_mode = effective.performance_mode.as_str().into();
        scenario.version_id = Some(instance.version_id.clone());
        scenario.requested_memory_mb = Some(memory.heap);
        let stages = stages.take();
        let mut prepared = PreparedSession {
            command,
            accounts: self.accounts.clone(),
            account: account_id,
            settings: self.settings.clone(),
            settings_revision: effective.global_config_revision,
            secrets,
            instance: admitted,
            scenario,
            credential_expires_at,
            telemetry,
            stages,
            memory,
        }
        .checked()?;
        prepared
            .stages
            .push(super::reports::since("session", "Session checks", began));
        Ok(prepared)
    }

    async fn signed_in(
        &self,
        account: Account,
        request: &LaunchRequest,
    ) -> Result<(LaunchAuthContext, Vec<String>, Option<u64>), LaunchError> {
        if account.id.kind() == AccountKind::Offline {
            return Ok((LaunchAuthContext::offline(account.name), Vec::new(), None));
        }
        let Ok((account, sign_in)) = self.auth.ready_sign_in(&account.id).await else {
            // The player's own worlds need no sign-in. The attempt may have shown that
            // the game isn't theirs any more.
            let to_server = matches!(request.quick_play, Some(QuickPlay::Server { .. }));
            let account = self.accounts.get(&account.id).ok();
            let account = account
                .filter(|account| account.owns_minecraft_java && !to_server)
                .ok_or(LaunchError::OnlineAccountUnavailable)?;
            let auth = LaunchAuthContext::player(account, NO_TOKEN.into());
            return Ok((auth, Vec::new(), None));
        };
        // The game shows a new skin that settles soon. It never waits for more:
        // the change goes on beside it, and Skins shows how it went.
        let settled = self.skins.flush_account(&account.id);
        let _ = tokio::time::timeout(SKIN_WAIT, settled).await;
        let token = sign_in.game_token().to_owned();
        let auth = LaunchAuthContext::player(account, token.clone());
        Ok((auth, vec![token], Some(sign_in.game_expires_at())))
    }
}

pub(super) fn launch_options(
    effective: &EffectiveLaunchSettings,
    max_memory_mb: i32,
) -> Result<LaunchOptions, LaunchError> {
    let resolution = match (effective.window_width, effective.window_height) {
        (0, 0) => None,
        (width, height) if width > 0 && height > 0 => Some((width as u32, height as u32)),
        _ => return Err(LaunchError::PlanRejected),
    };
    Ok(LaunchOptions {
        min_memory_mb: effective.min_memory_mb.min(max_memory_mb),
        max_memory_mb,
        resolution,
        extra_jvm_args: super::plan::split_extra_args(&effective.extra_jvm_args)
            .map_err(|_| LaunchError::PlanRejected)?,
        jvm_preset: effective.jvm_preset,
        performance_mode: effective.performance_mode,
        ..Default::default()
    })
}
