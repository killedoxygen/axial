//! Public launch admission. Only this owner may turn a launch request into a
//! prepared session; transport input never contains executable paths or args.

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
use crate::storage::MetadataStore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use ts_rs::TS;

use super::session::SessionSnapshot;
use super::{
    delivery::Offer,
    linking,
    model::{LaunchAuthContext, LaunchOptions, LaunchPlanRequest},
    mods::ModSet,
    newer::NewerJava,
    prepare::{Again, Memory, PreparedSession},
    session::{SessionError, SessionManager},
};
use crate::{
    accounts::{
        directory::AccountDirectory,
        model::{AccountKind, LaunchAuthMode},
        selection::{CapturedAccount, CapturedSelection},
        session::AuthService,
    },
    files::ScopedDirectory,
    guard::Guard,
    install::queue::{InstallError, InstallQueue},
    instances::{
        directory::{InstanceDirectories, RegisteredInstance},
        model::InstanceError,
    },
    runtime::{discovery::RuntimeDiscovery, model::JavaDiscoveryError},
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
    pub(super) storage: Arc<MetadataStore>,
    intents: LaunchIntents,
    pub(super) ahead: Arc<super::ahead::Ahead>,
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
            storage: instances.registry().shared_storage(),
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
            ahead: Arc::default(),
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
        if let (Some(guard), Some(mods)) = (&self.guard, &mods)
            && !Box::pin(guard.admits(&instance.id, mods)).await
        {
            return Err(LaunchError::DangerousMods);
        }
        Ok(mods)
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
            &admitted.record().instance.loader_key,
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
        let (this, admitted) = (self.clone(), first.instance().clone());
        let (telemetry, memory) = (first.telemetry(), first.memory().clone());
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
        // The task owner keeps the exact extraction even if a later
        // preparation step panics before handing it to the session.
        let native_retention = Arc::new(Mutex::new(None));
        let library_retention = Arc::new(super::libraries::Retention::new(
            admitted.game_directory().clone(),
        ));
        let retained = (
            admitted.clone(),
            native_retention.clone(),
            library_retention.clone(),
        );
        let coordinator = self.clone();
        let task = self.tasks.try_spawn(retained, move |cancel| async move {
            let prepared = coordinator
                .prepare(
                    admitted,
                    &request,
                    &cancel,
                    &native_retention,
                    library_retention.clone(),
                    telemetry,
                    memory,
                )
                .await;
            let result = then(coordinator, request, prepared).await;
            super::libraries::settle(library_retention).await;
            result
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
            self.runtimes
                .with_probe_options(super::jvm::automatic_args(major))
        } else {
            self.runtimes.clone()
        }
    }

    /// Captures the account selection and effective settings.
    fn capture(
        &self,
        instance: &crate::instances::model::Instance,
        username: Option<&str>,
    ) -> Result<(CapturedSelection, EffectiveLaunchSettings, String), LaunchError> {
        let selection = CapturedSelection::capture(&self.accounts)
            .map_err(|_| LaunchError::AccountUnavailable)?;
        if let Some(account) = selection.account() {
            if account.kind().launch_mode() != account.launch_auth_mode() {
                return Err(LaunchError::OnlineAccountUnavailable);
            }
            if account.kind() == AccountKind::Offline
                && username
                    .filter(|value| !value.trim().is_empty())
                    .is_some_and(|name| name.trim() != account.display_name())
            {
                return Err(LaunchError::AccountChanged);
            }
        }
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
        let player_name = selection
            .account()
            .map_or_else(
                || {
                    username
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| global.offline_username())
                },
                CapturedAccount::display_name,
            )
            .to_owned();
        Ok((selection, settings, player_name))
    }

    /// Prepares one accepted launch. Account work runs beside the installation
    /// chain; within it the runtime and natives run beside the ordered
    /// game-library and asset effects once the version names its runtime.
    /// Every branch is joined before any result is used, so a failure never
    /// abandons accepted sibling work, and a published native directory is
    /// settled on every refusal.
    #[allow(clippy::too_many_arguments)]
    async fn prepare(
        &self,
        admitted: RegisteredInstance,
        request: &LaunchRequest,
        cancellation: &CancellationToken,
        native_retention: &Mutex<Option<Arc<crate::install::vanilla::PreparedNatives>>>,
        library_retention: Arc<super::libraries::Retention>,
        telemetry: Arc<super::session::LaunchAttemptTelemetry>,
        memory: Option<Memory>,
    ) -> Result<PreparedSession, LaunchError> {
        let result = self
            .prepare_admitted(
                admitted,
                request,
                cancellation,
                native_retention,
                library_retention,
                telemetry,
                memory,
            )
            .await;
        if result.is_err() {
            let natives = native_retention
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            super::prepare::settle_natives(natives).await;
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_admitted(
        &self,
        admitted: RegisteredInstance,
        request: &LaunchRequest,
        cancellation: &CancellationToken,
        native_retention: &Mutex<Option<Arc<crate::install::vanilla::PreparedNatives>>>,
        library_retention: Arc<super::libraries::Retention>,
        telemetry: Arc<super::session::LaunchAttemptTelemetry>,
        memory: Option<Memory>,
    ) -> Result<PreparedSession, LaunchError> {
        let stages = super::reports::StageTimings::default();
        stages.record(telemetry.admission());
        let began = std::time::Instant::now();
        let host = super::resources::capture_host();
        let (selection, mut effective, player_name) =
            self.capture(&admitted.record().instance, request.username.as_deref())?;
        if let Some(value) = request.max_memory_mb.filter(|value| *value > 0) {
            effective.heap = crate::settings::HeapChoice::Explicit(value);
        }
        if let Some(value) = request.min_memory_mb.filter(|value| *value > 0) {
            effective.min_memory_mb = value;
        }
        let instance = admitted.record().instance.clone();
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
        // The heap is decided against every other running game's reservation
        // and reserved for this session's life in the same step.
        let work = axial_resource::process_physical_work();
        let is_second = memory.is_some();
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
        let version_guard = axial_minecraft::VersionBundleReadGuard::acquire(&library_operation)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::WouldBlock => LaunchError::InstanceBusy,
                _ => LaunchError::LibraryUnavailable,
            })?;
        stages.since("capture", "Settings and heap", began);
        let account = stages.time("account", "Account", self.signed_in(selection, player_name));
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
            libraries: library_retention,
        };
        let (account, installation) = tokio::join!(account, Box::pin(self.installation(preparing)));
        let Installation {
            installed,
            java,
            game_libraries,
            game_assets,
        } = installation?;
        let Java {
            runtime,
            launcher_args,
            natives: prepared_natives,
            mods,
            newer,
            offer,
        } = java;
        let (selection, auth, secrets, credential_expires_at) = account?;
        options.launcher_args = launcher_args;
        options.defer_metadata_gc = instance.loader_key == "vanilla"
            && super::resources::has_startup_headroom(&host, work.activity().reserved_mib);
        let began = std::time::Instant::now();
        let linkable =
            optimizes(&effective, &options) && runtime.managed.is_some() && !offer.refused;
        let mut fallback = if is_second {
            "crashed"
        } else if !effective.auto_optimize {
            "disabled"
        } else if runtime.managed.is_some() {
            if offer.ready.is_some() {
                options.delivery = offer.ready;
                "changed"
            } else {
                offer.missing()
            }
        } else {
            "custom_java"
        };
        stages.since("delivery", "Runtime decision", began);
        if cancellation.is_cancelled() {
            return Err(LaunchError::Cancelled);
        }
        let mut command = stages
            .time("plan", "Launch command", async {
                let mut command = super::plan::build_admitted(
                    LaunchPlanRequest {
                        quick_play,
                        library_operation,
                        library_dir,
                        target_version_id: instance.minecraft_version.clone(),
                        game_dir,
                        auth,
                        runtime: runtime.probe,
                        managed_launch: runtime.managed,
                        newer,
                        installed,
                        version_guard,
                        prepared_natives,
                        game_assets,
                        settings: options,
                    },
                    &work,
                    cancellation,
                )
                .await?;
                if linkable {
                    command.start = super::start::Start::of(
                        &command.library_operation,
                        &command.library_dir,
                        command.runtime.info().major,
                        &command.installed.version().main_class,
                    );
                }
                if linkable {
                    let found = linking::lookup(
                        &self.storage,
                        &instance.id,
                        &command,
                        mods.as_ref(),
                        admitted.game_directory(),
                    );
                    match found.await {
                        Ok(linked) => command.linked = linked,
                        Err(_) => fallback = "failed",
                    }
                }
                if let Some(linked) = &command.linked {
                    let reserved = work.activity().reserved_mib;
                    let crowded = super::resources::crowds_out(&host, reserved, linked.size());
                    if crowded && linked.is_far().await {
                        command.linked = None;
                        fallback = "little_memory";
                    } else {
                        linked.read_ahead();
                    }
                }
                Ok::<_, LaunchError>(command)
            })
            .await?;
        let began = std::time::Instant::now();
        if super::resources::is_tight(&host, work.activity().reserved_mib) {
            self.installs.release_idle_preparations();
        }
        command.game_libraries = game_libraries;
        if cancellation.is_cancelled() {
            return Err(LaunchError::Cancelled);
        }
        let mut scenario = super::reports::LaunchProofScenario::default();
        scenario.performance_mode = effective.performance_mode.as_str().into();
        scenario.version_id = Some(instance.version_id.clone());
        scenario.requested_memory_mb = Some(memory.heap);
        let mut stages = stages.take();
        if let Some(stage) = stages.iter_mut().find(|s| s.stage == "runtime_selection") {
            stage.result = None;
            stage.fallback_reason = Some(fallback.into());
        }
        let mut prepared = PreparedSession::new(
            instance.id,
            instance.version_id,
            command,
            self.accounts.clone(),
            selection,
            self.settings.clone(),
            effective.global_config_revision,
            secrets,
            admitted,
            scenario,
            credential_expires_at,
            telemetry,
            stages,
            memory,
        )?;
        prepared.record(super::reports::since("session", "Session checks", began));
        Ok(prepared)
    }

    async fn signed_in(
        &self,
        selection: CapturedSelection,
        player_name: String,
    ) -> Result<
        (
            CapturedSelection,
            LaunchAuthContext,
            Vec<String>,
            Option<u64>,
        ),
        LaunchError,
    > {
        let Some(account) = selection.account() else {
            selection
                .validate(&self.accounts)
                .map_err(|_| LaunchError::AccountChanged)?;
            let auth = LaunchAuthContext::offline(player_name);
            return Ok((selection, auth, Vec::new(), None));
        };
        let (account, auth, secrets, expires) = self.prepare_auth(account.clone()).await?;
        Ok((
            CapturedSelection::from_account(account),
            auth,
            secrets,
            expires,
        ))
    }

    async fn prepare_auth(
        &self,
        mut capture: CapturedAccount,
    ) -> Result<(CapturedAccount, LaunchAuthContext, Vec<String>, Option<u64>), LaunchError> {
        self.accounts
            .validate_capture(&capture)
            .map_err(|_| LaunchError::AccountChanged)?;
        if capture.launch_auth_mode() == LaunchAuthMode::Offline {
            let auth = LaunchAuthContext::offline(capture.display_name());
            if auth.uuid != capture.minecraft_uuid() {
                return Err(LaunchError::AccountUnavailable);
            }
            return Ok((capture, auth, Vec::new(), None));
        }
        if !capture.owns_minecraft_java() {
            return Err(LaunchError::OnlineAccountUnavailable);
        }
        let credentials = match self.auth.launch_credentials(&capture).await {
            Ok(credentials) => credentials,
            Err(_) => {
                capture = self
                    .auth
                    .refresh(capture)
                    .await
                    .map_err(|_| LaunchError::OnlineAccountUnavailable)?;
                self.auth
                    .launch_credentials(&capture)
                    .await
                    .map_err(|_| LaunchError::OnlineAccountUnavailable)?
            }
        };
        // The game shows a new skin that settles soon. It never waits for more:
        // the change goes on beside it, and Skins shows how it went.
        let settled = self.skins.flush_account(capture.account_id());
        let _ = tokio::time::timeout(SKIN_WAIT, settled).await;
        let token = credentials.minecraft_access_token().to_owned();
        let auth = LaunchAuthContext {
            player_name: capture.display_name().into(),
            uuid: capture.minecraft_uuid().into(),
            access_token: token.clone(),
            client_id: String::new(),
            xuid: String::new(),
            user_type: "msa".into(),
        };
        Ok((
            capture,
            auth,
            vec![token],
            Some(credentials.minecraft_expires_at()),
        ))
    }
}

/// Optional products cover the settings that Axial chooses itself.
pub(super) fn optimizes(effective: &EffectiveLaunchSettings, options: &LaunchOptions) -> bool {
    effective.auto_optimize && effective.java_path.is_empty() && options.extra_jvm_args.is_empty()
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
        min_memory_mb: Some(effective.min_memory_mb.min(max_memory_mb)),
        max_memory_mb: Some(max_memory_mb),
        resolution,
        extra_jvm_args: super::plan::split_extra_args(&effective.extra_jvm_args)
            .map_err(|_| LaunchError::PlanRejected)?,
        jvm_preset: effective.jvm_preset.as_str().into(),
        performance_mode: effective.performance_mode,
        ..Default::default()
    })
}
