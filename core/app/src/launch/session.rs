//! The one owner of running games. A session is started here or taken back from
//! an Axial that ended before its game; from then on both are the same.
//! Accepted work survives loss of the HTTP waiter. Only the launch coordinator
//! can supply a `PreparedSession`; this module has no public command constructor.

use super::{
    QuickPlay,
    games::{Game, GameProcess, GameStore},
    logs::{LogCollector, LogEntry, LogStream, Redactor},
    outcome::{
        FailureClass, LaunchEvidence, SessionExitFacts, SessionOutcome, SessionOutcomeKind,
        classify_session_outcome,
    },
    output::{self, Output},
    prepare::{Again, PreparedSession},
    reports::{LaunchProofRecord, LaunchReportStore, ReportError, SessionReportInput},
    tool::blocking,
};
use crate::{
    instances::{
        directory::{InstanceDirectories, RegisteredInstance},
        model::InstanceId,
    },
    public::Tone,
    storage::{MetadataStore, StorageResult},
    tasks::{CancellationToken, SpawnError, TaskOwner},
    telemetry::{
        Telemetry, TelemetryErrorKind, TelemetryEvent, TelemetryLaunchOutcome, TelemetryLoader,
    },
};
use axial_fs::FileTrouble;
use axial_minecraft::process::{OwnedProcess, ProcessIdentity};
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use ts_rs::TS;

const RETAINED_TERMINAL_SESSIONS: usize = 64;
const MAX_SESSION_IDENTITIES: usize = 4096;
pub(super) const STARTUP_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);

/// One accepted attempt spans preparation and its eventual process. Completion
/// measures startup, not game exit; later stops/crashes cannot duplicate it.
pub(super) struct LaunchAttemptTelemetry {
    clock: super::reports::LaunchClock,
    telemetry: Option<Arc<Telemetry>>,
    loader: Option<TelemetryLoader>,
    completed: AtomicBool,
}

impl LaunchAttemptTelemetry {
    #[cfg(test)]
    pub(super) fn started(telemetry: Option<Arc<Telemetry>>, loader: &str) -> Arc<Self> {
        Self::begin(
            super::reports::LaunchClock::received(None),
            telemetry,
            loader,
        )
    }

    pub(super) fn begin(
        clock: super::reports::LaunchClock,
        telemetry: Option<Arc<Telemetry>>,
        loader: &str,
    ) -> Arc<Self> {
        let loader = TelemetryLoader::from_key(loader);
        if let Some(telemetry) = &telemetry {
            telemetry.emit(TelemetryEvent::LaunchStarted { loader });
        }
        Arc::new(Self {
            clock,
            telemetry,
            loader,
            completed: AtomicBool::new(false),
        })
    }

    fn complete(&self, outcome: TelemetryLaunchOutcome, error: Option<TelemetryErrorKind>) {
        if self.completed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(telemetry) = &self.telemetry {
            telemetry.emit(TelemetryEvent::LaunchCompleted {
                loader: self.loader,
                outcome,
            });
            if let Some(kind) = error {
                telemetry.emit(TelemetryEvent::ErrorCaptured { kind });
            }
        }
    }

    pub(super) fn admission(&self) -> super::reports::LaunchProofStage {
        self.clock.admission()
    }

    pub(super) fn failure(&self, error: Option<TelemetryErrorKind>) {
        self.complete(TelemetryLaunchOutcome::Failure, error);
    }

    /// The player changed their mind before the game was up.
    fn stopped(&self) {
        self.complete(TelemetryLaunchOutcome::Stopped, None);
    }

    pub(super) fn observe_startup(&self, boot: bool, has_output: bool, elapsed: Duration) -> bool {
        if boot || has_output && elapsed >= STARTUP_OBSERVATION_TIMEOUT {
            self.complete(TelemetryLaunchOutcome::Success, None);
            return true;
        }
        false
    }
}

/// An attempt that ends without a result never started its game.
impl Drop for LaunchAttemptTelemetry {
    fn drop(&mut self) {
        self.failure(None);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Starting,
    Running,
    Stopping,
    Settling,
    Unresolved,
    Exited,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct SessionViewModel {
    pub state_id: String,
    pub label: String,
    pub progress_pct: u8,
    pub terminal: bool,
    pub playing: bool,
    pub process_live: bool,
    pub can_stop: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct SessionNotice {
    pub message: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct SessionLogsResponse {
    pub entries: Vec<LogEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct SessionSnapshot {
    pub session_id: String,
    pub instance_id: InstanceId,
    pub revision: u64,
    pub phase: SessionPhase,
    pub launched_at: String,
    pub started_at_ms: Option<u64>,
    pub pid: Option<u32>,
    /// True while any owned process may still execute, including descendants.
    pub process_alive: bool,
    pub stop_allowed: bool,
    pub exit_code: Option<i32>,
    pub tree_settled: bool,
    pub output_drained: bool,
    pub boot_observed: bool,
    pub outcome: Option<SessionOutcome>,
    pub notice: Option<SessionNotice>,
    pub view_model: SessionViewModel,
    /// The first start of this Play crashed.
    #[serde(skip)]
    #[ts(skip)]
    pub(super) is_second_start: bool,
    /// The player's Microsoft account plays without a sign-in.
    #[serde(skip)]
    #[ts(skip)]
    pub(super) is_signed_out: bool,
}

impl SessionSnapshot {
    fn starting(game: &Game) -> Self {
        let mut snapshot = Self {
            session_id: game.session_id.clone(),
            instance_id: game.instance_id.clone(),
            revision: 1,
            launched_at: game.launched_at.clone(),
            phase: SessionPhase::Starting,
            started_at_ms: None,
            pid: None,
            process_alive: false,
            stop_allowed: true,
            exit_code: None,
            tree_settled: false,
            output_drained: false,
            boot_observed: false,
            outcome: None,
            notice: None,
            view_model: SessionViewModel {
                state_id: String::new(),
                label: String::new(),
                progress_pct: 0,
                terminal: false,
                playing: false,
                process_live: false,
                can_stop: true,
            },
            is_second_start: false,
            is_signed_out: false,
        };
        snapshot.project();
        snapshot
    }

    fn report_unavailable(&mut self) {
        self.notice = Some(SessionNotice {
            message:
                "The session ended and cleanup is complete, but its launch report is unavailable."
                    .into(),
            tone: Tone::Warn,
        });
    }

    fn project(&mut self) {
        self.notice = if self.phase == SessionPhase::Unresolved {
            Some(SessionNotice {
                message: "Session cleanup is unfinished. The instance remains in use.".to_owned(),
                tone: Tone::Warn,
            })
        } else if self.phase == SessionPhase::Exited {
            let message = self.outcome.as_ref().and_then(SessionOutcome::message);
            message.map(|message| SessionNotice {
                message: message.to_owned(),
                tone: Tone::Err,
            })
        } else {
            self.is_signed_out.then(|| SessionNotice {
                message:
                    "You're playing without a sign-in. Your own worlds work, online servers don't."
                        .to_owned(),
                tone: Tone::Warn,
            })
        };
        let starting = if self.is_second_start {
            "Starting Minecraft the normal way"
        } else {
            "Starting Minecraft"
        };
        let (state, label, progress) = match self.phase {
            SessionPhase::Starting if self.process_alive => ("starting", starting, 65),
            SessionPhase::Starting => ("starting", starting, 25),
            SessionPhase::Running => ("running", "Playing", 100),
            SessionPhase::Stopping => ("stopping", "Stopping Minecraft", 100),
            SessionPhase::Settling => ("stopping", "Finishing session", 100),
            SessionPhase::Unresolved => ("unresolved", "Session cleanup needs attention", 100),
            SessionPhase::Exited => ("exited", "Session ended", 100),
        };
        self.view_model = SessionViewModel {
            state_id: state.to_owned(),
            label: label.to_owned(),
            progress_pct: progress,
            terminal: self.phase == SessionPhase::Exited,
            playing: self.phase == SessionPhase::Running && self.process_alive,
            process_live: self.process_alive,
            can_stop: self.stop_allowed,
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    #[error("A game session already owns this instance.")]
    Busy,
    #[error("The game session is not available.")]
    NotFound,
    #[error("New game sessions are unavailable while the application closes.")]
    Closing,
    #[error("The application cannot accept another game session right now.")]
    AtCapacity,
    #[error(transparent)]
    Unrecorded(FileTrouble),
}

pub(super) struct EntryState {
    snapshot: SessionSnapshot,
    pub(super) logs: LogCollector,
    stages: Vec<super::reports::LaunchProofStage>,
    milestones: Vec<super::reports::LaunchProofStage>,
    process_started: Option<tokio::time::Instant>,
    boot_duration_ms: Option<u64>,
    report_unavailable: bool,
    is_ended_from_outside: bool,
    /// The admission of the instance for as long as the session lives.
    instance: Option<RegisteredInstance>,
    game: Game,
}

pub(super) struct SessionEntry {
    pub(super) state: Mutex<EntryState>,
    snapshot: watch::Sender<SessionSnapshot>,
    pub(super) stop: watch::Sender<bool>,
    changes: watch::Sender<u64>,
    store: SessionStore,
    pub(super) telemetry: Arc<LaunchAttemptTelemetry>,
}

#[derive(Clone)]
struct SessionStore {
    metadata: Arc<MetadataStore>,
    reports: LaunchReportStore,
    games: GameStore,
}

impl SessionStore {
    async fn record(&self, game: Game) -> Result<(), FileTrouble> {
        let games = self.games.clone();
        tokio::task::spawn_blocking(move || games.save(&game))
            .await
            .map_or(Err(FileTrouble::Unknown), |saved| {
                saved.map_err(|error| error.trouble())
            })
    }
}

/// Known only after native cleanup and either verified child/tree/output
/// settlement or the branch which never created a child.
pub(super) enum SettledProcess {
    NoChild {
        stopped: bool,
    },
    ChildExited {
        facts: SessionExitFacts,
        startup_stalled: bool,
    },
}

impl SettledProcess {
    fn outcome(&self, version: &str, logs: &LogCollector) -> SessionOutcome {
        let mut evidence = logs.evidence().clone();
        let facts = match *self {
            Self::NoChild { stopped: false } => return SessionOutcome::spawn_failed(),
            Self::NoChild { stopped: true } => SessionExitFacts {
                stop_requested: true,
                ..Default::default()
            },
            Self::ChildExited {
                facts,
                startup_stalled,
            } => {
                if startup_stalled {
                    evidence.observe_failure(FailureClass::StartupStalled);
                } else if evidence.pixel_format_refused
                    && matches!(
                        version,
                        "13w23b" | "13w23a" | "13w22a" | "13w21b" | "13w21a" | "13w19a" | "13w18c"
                    )
                    && (facts.exit_code, facts.stop_requested) == (Some(-1), false)
                {
                    // These clients exit on the first refusal, without the normal display retry.
                    evidence.observe_failure(FailureClass::GraphicsUnavailable);
                }
                facts
            }
        };
        classify_session_outcome(facts, &evidence)
    }
}

impl SessionEntry {
    fn new(
        game: Game,
        secrets: Vec<String>,
        stages: Vec<super::reports::LaunchProofStage>,
        telemetry: Arc<LaunchAttemptTelemetry>,
        instance: Option<RegisteredInstance>,
        store: SessionStore,
        changes: watch::Sender<u64>,
    ) -> Arc<Self> {
        let snapshot = SessionSnapshot::starting(&game);
        Arc::new(Self {
            snapshot: watch::channel(snapshot.clone()).0,
            state: Mutex::new(EntryState {
                snapshot,
                logs: LogCollector::for_version(secrets, &game.version_id),
                stages,
                milestones: Vec::new(),
                process_started: None,
                boot_duration_ms: None,
                report_unavailable: false,
                is_ended_from_outside: false,
                instance,
                game,
            }),
            stop: watch::channel(false).0,
            changes,
            store,
            telemetry,
        })
    }

    /// The first start crashed, and the session goes on with another one. Nothing of the
    /// first says anything about it.
    pub(super) async fn start_again(
        &self,
        prepared: &mut PreparedSession,
    ) -> Result<(), FileTrouble> {
        let game = {
            let mut state = self.lock();
            let version = state.game.version_id.clone();
            state.logs = LogCollector::for_version(prepared.take_secrets(), &version);
            state.stages = prepared.stages().to_vec();
            state.milestones.clear();
            state.process_started = None;
            state.boot_duration_ms = None;
            state.instance = Some(prepared.instance().clone());
            state.game.process = None;
            state.game.clone()
        };
        self.publish(|snapshot| {
            snapshot.pid = None;
            snapshot.exit_code = None;
            snapshot.tree_settled = false;
            snapshot.output_drained = false;
            snapshot.boot_observed = false;
        });
        self.store.record(game).await
    }

    pub(super) fn outcome(&self, process: &SettledProcess) -> SessionOutcome {
        let state = self.lock();
        process.outcome(&state.game.version_id, &state.logs)
    }

    /// Ends the session: keeps its report and releases the instance.
    pub(super) async fn finish(self: &Arc<Self>, process: SettledProcess) {
        let outcome = self.outcome(&process);
        match process {
            SettledProcess::NoChild { stopped: false } => self.telemetry.failure(None),
            SettledProcess::ChildExited {
                facts,
                startup_stalled,
            } if startup_stalled || !facts.stop_requested => self
                .telemetry
                .failure(Some(TelemetryErrorKind::LaunchStartupFailed)),
            _ => self.telemetry.stopped(),
        }
        let (entry, result) = (Arc::clone(self), outcome.clone());
        let is_kept = blocking(move || Ok(entry.keep(&result))).await;
        {
            let mut state = self.lock();
            state.report_unavailable = !is_kept.unwrap_or(false);
            state.is_ended_from_outside = matches!(
                process,
                SettledProcess::ChildExited { facts, startup_stalled: false }
                    if !facts.stop_requested && facts.is_ended_from_outside()
            );
            state.logs.clear_secrets();
            state.instance = None;
        }
        self.publish(|snapshot| {
            snapshot.phase = SessionPhase::Exited;
            snapshot.stop_allowed = false;
            snapshot.process_alive = false;
            snapshot.tree_settled = true;
            snapshot.output_drained = true;
            snapshot.outcome = Some(outcome);
        });
    }

    /// Whether the report was saved. Nothing here holds the instance back: the
    /// next start asks the system which games still run.
    fn keep(&self, outcome: &SessionOutcome) -> bool {
        let (report, game, boot_observed) = {
            let state = self.lock();
            (
                self.report(&state, outcome),
                state.game.clone(),
                state.snapshot.boot_observed,
            )
        };
        let saved = self
            .store
            .reports
            .record(report, &Redactor::new(Vec::new()));
        if let Err(error) = &saved {
            let reason = match error {
                ReportError::Invalid => "invalid",
                ReportError::TooLarge => "too_large",
                ReportError::ConflictingSession => "conflict",
                ReportError::Storage(_) => "storage",
            };
            tracing::warn!(reason, "The report of a game could not be saved");
        }
        let came_up_and_ended_well = boot_observed
            && matches!(
                outcome.kind,
                SessionOutcomeKind::Clean | SessionOutcomeKind::Stopped
            );
        let games = &self.store.games;
        let kept = games.remove(&game.session_id).and_then(|()| {
            came_up_and_ended_well
                .then(|| games.arrived(&game))
                .unwrap_or(Ok(()))
        });
        if kept.is_err() {
            tracing::warn!("The end of a game could not be recorded; the next start finds out");
        }
        saved.is_ok()
    }

    pub(super) fn storage(&self) -> Arc<MetadataStore> {
        self.store.metadata.clone()
    }

    fn report(&self, state: &EntryState, outcome: &SessionOutcome) -> LaunchProofRecord {
        let game = &state.game;
        let mut report = LaunchProofRecord::from_session(SessionReportInput {
            session_id: game.session_id.clone(),
            instance_id: game.instance_id.to_string(),
            version_id: game.version_id.clone(),
            launched_at: game.launched_at.clone(),
            ended_at: crate::timestamp::millis(time::UtcDateTime::now()),
            outcome: outcome.clone(),
            entries: state.logs.entries(),
            exit_code: state.snapshot.exit_code,
            boot_duration_ms: state.boot_duration_ms,
            logs_dropped: state.logs.dropped_entries(),
        });
        report.scenario = game.scenario.clone();
        report.stages = state.stages.clone();
        let runtime = game.process.as_ref().and_then(|it| it.runtime.clone());
        if let Some(stage) = report
            .stages
            .iter_mut()
            .find(|stage| stage.stage == "runtime_selection")
        {
            // With little memory a prepared game goes without what its loader would have saved.
            let is_kept = stage.fallback_reason.as_deref() == Some("little_memory");
            if runtime.as_deref() != Some("original") && !is_kept {
                stage.fallback_reason = None;
            }
            stage.result = runtime;
        }
        report.stages.extend_from_slice(&state.milestones);
        report
    }

    pub(super) fn publish(&self, update: impl FnOnce(&mut SessionSnapshot)) {
        let mut state = self.lock();
        let before = state.snapshot.clone();
        update(&mut state.snapshot);
        state.snapshot.project();
        if state.report_unavailable && state.snapshot.phase == SessionPhase::Exited {
            state.snapshot.report_unavailable();
        }
        if state.snapshot != before {
            state.snapshot.revision = state
                .snapshot
                .revision
                .checked_add(1)
                .expect("session revision exhausted");
            self.snapshot.send_replace(state.snapshot.clone());
            self.changes
                .send_modify(|revision| *revision = revision.saturating_add(1));
        }
    }

    pub(super) fn milestone(&self, stage: super::reports::LaunchProofStage) {
        self.lock().milestones.push(stage);
    }

    /// Without the record the game runs all the same, but a start after a crash
    /// has to look for it.
    pub(super) async fn process_started(
        self: &Arc<Self>,
        process: &OwnedProcess,
        runtime: &'static str,
    ) {
        let started_at_ms = now_ms();
        let pid = process.pid();
        let identity = pid.and_then(|pid| ProcessIdentity::of(pid).ok().flatten());
        let game = {
            let mut state = self.lock();
            state.process_started = Some(tokio::time::Instant::now());
            self.telemetry.clock.record_spawn(&mut state.milestones);
            state.game.process = identity.map(|identity| GameProcess {
                identity,
                started_at_ms,
                runtime: Some(runtime.into()),
            });
            state.game.clone()
        };
        self.publish(|snapshot| {
            snapshot.pid = pid;
            snapshot.process_alive = true;
            snapshot.started_at_ms = Some(started_at_ms);
        });
        if game.process.is_some() && self.store.record(game).await.is_err() {
            tracing::warn!("The process of a game could not be recorded");
        }
    }

    pub(super) fn instance(&self) -> Option<RegisteredInstance> {
        self.lock().instance.clone()
    }

    pub(super) fn output(&self, stream: LogStream, bytes: Option<&[u8]>) {
        let mut state = self.lock();
        match bytes {
            Some(bytes) => state.logs.push(stream, bytes),
            None => state.logs.finish_stream(stream),
        };
        let boot = state.logs.evidence().boot_observed;
        if boot && state.boot_duration_ms.is_none() {
            state.boot_duration_ms = state
                .process_started
                .map(|started| started.elapsed().as_millis().min(u64::MAX as u128) as u64);
        }
        let drained = state.logs.outputs_drained();
        drop(state);
        self.publish(|snapshot| {
            snapshot.boot_observed = boot;
            snapshot.output_drained = drained;
        });
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, EntryState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// A graphics error dialog can stay alive and print output without ever starting the game.
    pub(super) fn startup_evidence(&self) -> Option<(bool, bool)> {
        let state = self.lock();
        let evidence = state.logs.evidence();
        if evidence
            .failure_classes
            .contains(&FailureClass::GraphicsUnavailable)
        {
            return None;
        }
        Some((evidence.boot_observed, state.logs.has_entries()))
    }

    pub(super) fn evidence(&self) -> LaunchEvidence {
        self.lock().logs.evidence().clone()
    }

    pub(super) fn current(&self) -> SessionSnapshot {
        self.snapshot.borrow().clone()
    }

    fn stop(&self) -> SessionSnapshot {
        // Exact entry identity means a late stop can never kill a new incarnation.
        if self.current().phase != SessionPhase::Exited {
            self.stop.send_replace(true);
            self.publish(|snapshot| {
                if matches!(
                    snapshot.phase,
                    SessionPhase::Starting | SessionPhase::Running
                ) {
                    snapshot.phase = SessionPhase::Stopping;
                }
            });
        }
        self.current()
    }
}

struct Registry {
    current: BTreeMap<InstanceId, String>,
    sessions: BTreeMap<String, Arc<SessionEntry>>,
    retired: BTreeMap<String, SessionSnapshot>,
    order: VecDeque<String>,
}

#[derive(Clone)]
pub struct SessionManager {
    tasks: TaskOwner,
    registry: Arc<Mutex<Registry>>,
    changes: watch::Sender<u64>,
    store: SessionStore,
}

impl SessionManager {
    pub fn new(tasks: TaskOwner, metadata: Arc<MetadataStore>) -> Result<Self, ReportError> {
        Ok(Self {
            tasks,
            registry: Arc::new(Mutex::new(Registry {
                current: BTreeMap::new(),
                sessions: BTreeMap::new(),
                retired: BTreeMap::new(),
                order: VecDeque::new(),
            })),
            changes: watch::channel(0).0,
            store: SessionStore {
                reports: LaunchReportStore::new(metadata.clone())?,
                games: GameStore::new(metadata.clone()),
                metadata,
            },
        })
    }

    pub(super) async fn start(
        &self,
        mut prepared: PreparedSession,
        quick_play: Option<QuickPlay>,
        again: Option<Again>,
    ) -> Result<SessionSnapshot, SessionError> {
        let game = Game {
            session_id: uuid::Uuid::new_v4().to_string(),
            instance_id: prepared.instance_id().clone(),
            version_id: prepared.version_id().to_owned(),
            launched_at: crate::timestamp::millis(time::UtcDateTime::now()),
            scenario: prepared.scenario().clone(),
            quick_play,
            process: None,
        };
        let session = game.session_id.clone();
        // The record comes before the process, so that no game is ever forgotten.
        let began = std::time::Instant::now();
        let recorded = self.store.record(game.clone()).await;
        recorded.map_err(SessionError::Unrecorded)?;
        prepared.record(super::reports::since("acceptance", "Launch record", began));
        let entry = SessionEntry::new(
            game,
            prepared.take_secrets(),
            prepared.stages().to_vec(),
            prepared.telemetry(),
            Some(prepared.instance().clone()),
            self.store.clone(),
            self.changes.clone(),
        );
        let prepared = Arc::new(prepared);
        // The task owner retains a separate preparation reference across a panic.
        let started = self.own(&entry, Arc::clone(&prepared), |entry, cancel| {
            super::supervise::run(prepared, again, entry, cancel)
        });
        if started.is_err() {
            let games = self.store.games.clone();
            let _ = blocking(move || games.remove(&session).map_err(std::io::Error::other)).await;
        }
        started
    }

    /// Takes back the games that an earlier Axial left running. Call it before
    /// anything else may touch an instance.
    pub fn take_back(&self, directories: &InstanceDirectories) -> StorageResult<()> {
        let mut running = Vec::new();
        for mut game in self.store.games.all()? {
            let session = game.session_id.clone();
            let Some(process) = self.find(&mut game, directories) else {
                self.store.games.remove(&session)?;
                continue;
            };
            running.push(session);
            if let Err(error) = self.follow(game, process, directories) {
                tracing::warn!(%error, "A running game could not be taken back");
            }
        }
        if let Ok(library) = directories.library().admit()
            && let Ok(library) = library.read_projection()
        {
            output::clean(&library, &running);
        }
        Ok(())
    }

    fn find(&self, game: &mut Game, directories: &InstanceDirectories) -> Option<OwnedProcess> {
        if game.process.is_none() {
            // Axial ended after the start and before it knew the process.
            let instance = directories.admit_read(&game.instance_id).ok()?;
            let folder = instance.game_directory().read_projection().ok()?;
            let since = crate::timestamp::parse(&game.launched_at)?.unix_timestamp();
            let (pid, started) = crate::system::java_in(&folder, since.try_into().ok()?)?;
            game.process = Some(GameProcess {
                identity: ProcessIdentity::of(pid).ok()??,
                started_at_ms: started * 1000,
                runtime: None,
            });
            self.store.games.save(game).ok()?;
        }
        OwnedProcess::take_back(&game.process.as_ref()?.identity)
    }

    fn follow(
        &self,
        game: Game,
        process: OwnedProcess,
        directories: &InstanceDirectories,
    ) -> Result<(), SessionError> {
        let started_at_ms = game.process.as_ref().map(|process| process.started_at_ms);
        let instance = directories
            .admit_to_play(&game.instance_id)
            .map_err(|_| SessionError::Busy)?;
        let library = instance.generation().read_projection();
        let output = Output::open(&library.map_err(|_| SessionError::Busy)?, &game.session_id);
        let heap = game.scenario.requested_memory_mb.unwrap_or(0).max(0) as u64;
        let activity = axial_resource::process_physical_work().begin_activity(|_| heap);
        activity.set_running(true);
        let entry = SessionEntry::new(
            game,
            // Lines with anything like a token stay hidden without knowing it.
            Vec::new(),
            Vec::new(),
            LaunchAttemptTelemetry::begin(super::reports::LaunchClock::received(None), None, ""),
            Some(instance.clone()),
            self.store.clone(),
            self.changes.clone(),
        );
        entry.publish(|snapshot| {
            snapshot.phase = SessionPhase::Running;
            snapshot.pid = process.pid();
            snapshot.process_alive = true;
            snapshot.started_at_ms = started_at_ms;
        });
        self.own(&entry, (instance, activity), |entry, cancel| {
            super::supervise::take_over(process, output, entry, cancel)
        })
        .map(drop)
    }

    /// Dropping the handle of the task only drops a waiter, not accepted work.
    fn own<G, F, W>(
        &self,
        entry: &Arc<SessionEntry>,
        retained: G,
        work: W,
    ) -> Result<SessionSnapshot, SessionError>
    where
        G: Send + 'static,
        F: Future<Output = ()> + Send + 'static,
        W: FnOnce(Arc<SessionEntry>, CancellationToken) -> F + Send + 'static,
    {
        let snapshot = entry.current();
        let mut registry = self.registry();
        if registry.sessions.len() + registry.retired.len() >= MAX_SESSION_IDENTITIES {
            return Err(SessionError::AtCapacity);
        }
        if registry
            .current
            .get(&snapshot.instance_id)
            .and_then(|id| registry.sessions.get(id))
            .is_some_and(|entry| entry.current().phase != SessionPhase::Exited)
        {
            return Err(SessionError::Busy);
        }
        let worker = Arc::clone(entry);
        self.tasks
            .try_spawn(retained, move |cancellation| work(worker, cancellation))
            .map_err(|error| match error {
                SpawnError::AtCapacity => SessionError::AtCapacity,
                SpawnError::Closed => SessionError::Closing,
            })?;
        let session = snapshot.session_id.clone();
        registry
            .current
            .insert(snapshot.instance_id.clone(), session.clone());
        registry.sessions.insert(session.clone(), Arc::clone(entry));
        registry.order.push_back(session);
        evict_terminal_history(&mut registry);
        self.changes
            .send_modify(|revision| *revision = revision.saturating_add(1));
        Ok(snapshot)
    }

    /// The world and the server that the player last went to directly, in a
    /// game that came up and ended well.
    pub(super) fn recent_targets(
        &self,
        id: &InstanceId,
        version: &str,
    ) -> StorageResult<Vec<QuickPlay>> {
        self.store.games.targets(id, version)
    }

    pub fn snapshot(&self, instance_id: &InstanceId) -> Option<SessionSnapshot> {
        self.entry(instance_id).map(|entry| entry.current())
    }

    /// Borrow only an accepted live session's exact target admission. The
    /// returned clone keeps its exclusion and generation pinned across Stop;
    /// terminal history itself must not keep those capabilities alive.
    pub(crate) fn running_instance(&self, instance_id: &InstanceId) -> Option<RegisteredInstance> {
        if self.tasks.is_closing() {
            return None;
        }
        let registry = self.registry();
        let entry = registry
            .current
            .get(instance_id)
            .and_then(|id| registry.sessions.get(id))?;
        let state = entry.lock();
        if state.snapshot.phase != SessionPhase::Running
            || !state.snapshot.process_alive
            || *entry.stop.borrow()
        {
            return None;
        }
        state.instance.clone()
    }

    pub fn snapshot_by_session_id(&self, session_id: &str) -> Option<SessionSnapshot> {
        let registry = self.registry();
        registry
            .sessions
            .get(session_id)
            .map(|entry| entry.current())
            .or_else(|| registry.retired.get(session_id).cloned())
    }

    pub fn snapshots(&self) -> Vec<SessionSnapshot> {
        let registry = self.registry();
        registry
            .current
            .values()
            .filter_map(|id| registry.sessions.get(id))
            .map(|entry| entry.current())
            .collect()
    }

    /// Whether somebody ended this game from outside, and not because its start hung.
    pub(crate) fn was_ended_from_outside(&self, session_id: &str) -> bool {
        let entry = self.entry_by_session_id(session_id);
        entry.is_some_and(|entry| entry.lock().is_ended_from_outside)
    }

    /// Whether this session ran with anything that Axial had prepared for it.
    pub(crate) fn was_faster(&self, session_id: &str) -> bool {
        let registry = self.registry();
        let Some(entry) = registry.sessions.get(session_id) else {
            return false;
        };
        let state = entry.lock();
        let runtime = state
            .game
            .process
            .as_ref()
            .and_then(|it| it.runtime.as_deref());
        !matches!(runtime, None | Some("original"))
    }

    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn subscribe(&self, instance_id: &InstanceId) -> Option<watch::Receiver<SessionSnapshot>> {
        self.entry(instance_id)
            .map(|entry| entry.snapshot.subscribe())
    }

    pub fn subscribe_by_session_id(
        &self,
        session_id: &str,
    ) -> Option<watch::Receiver<SessionSnapshot>> {
        self.entry_by_session_id(session_id)
            .map(|entry| entry.snapshot.subscribe())
    }

    pub fn logs(&self, instance_id: &InstanceId) -> Vec<LogEntry> {
        self.entry(instance_id)
            .map(|entry| entry.lock().logs.entries())
            .unwrap_or_default()
    }

    pub fn logs_by_session_id(&self, session_id: &str) -> Option<Vec<LogEntry>> {
        self.entry_by_session_id(session_id)
            .map(|entry| entry.lock().logs.entries())
            .or_else(|| {
                self.store
                    .reports
                    .get(session_id)
                    .ok()
                    .flatten()
                    .map(|report| report.logs)
            })
    }

    pub fn stop(&self, instance_id: &InstanceId) -> Result<SessionSnapshot, SessionError> {
        self.entry(instance_id)
            .map(|entry| entry.stop())
            .ok_or(SessionError::NotFound)
    }

    pub fn stop_by_session_id(&self, session_id: &str) -> Result<SessionSnapshot, SessionError> {
        self.entry_by_session_id(session_id)
            .map(|entry| entry.stop())
            .or_else(|| self.snapshot_by_session_id(session_id))
            .ok_or(SessionError::NotFound)
    }

    #[cfg(all(test, unix))]
    pub(super) async fn stop_all(&self) {
        let mut changes = self.subscribe_changes();
        let entries = self
            .registry()
            .sessions
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for entry in &entries {
            entry.stop();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while entries
                .iter()
                .any(|entry| entry.current().phase != SessionPhase::Exited)
            {
                changes.changed().await.unwrap();
            }
        })
        .await
        .expect("the games end");
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn entry(&self, instance_id: &InstanceId) -> Option<Arc<SessionEntry>> {
        let registry = self.registry();
        registry
            .current
            .get(instance_id)
            .and_then(|id| registry.sessions.get(id))
            .cloned()
    }

    fn entry_by_session_id(&self, session_id: &str) -> Option<Arc<SessionEntry>> {
        self.registry().sessions.get(session_id).cloned()
    }
}

fn evict_terminal_history(registry: &mut Registry) {
    let mut terminal_count = registry
        .sessions
        .values()
        .filter(|entry| entry.current().phase == SessionPhase::Exited)
        .count();
    registry.order.retain(|id| {
        if terminal_count <= RETAINED_TERMINAL_SESSIONS {
            return true;
        }
        let Some(entry) = registry.sessions.get(id) else {
            return false;
        };
        let snapshot = entry.current();
        if snapshot.phase != SessionPhase::Exited {
            return true;
        }
        if registry.current.get(&snapshot.instance_id) == Some(id) {
            registry.current.remove(&snapshot.instance_id);
        }
        registry.sessions.remove(id);
        registry.retired.insert(id.clone(), snapshot);
        terminal_count -= 1;
        false
    });
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[cfg(test)]
fn entry_for_instance(
    storage: Arc<MetadataStore>,
    telemetry: Option<Arc<Telemetry>>,
    instance_id: InstanceId,
    instance: Option<RegisteredInstance>,
) -> Arc<SessionEntry> {
    let manager = SessionManager::new(TaskOwner::new(1), storage).unwrap();
    let game = Game {
        session_id: uuid::Uuid::new_v4().to_string(),
        instance_id,
        version_id: "1.21.1".into(),
        launched_at: crate::timestamp::millis(time::UtcDateTime::now()),
        scenario: super::reports::LaunchProofScenario {
            performance_mode: "vanilla".into(),
            ..Default::default()
        },
        quick_play: None,
        process: None,
    };
    SessionEntry::new(
        game,
        vec!["session-secret".into()],
        Vec::new(),
        LaunchAttemptTelemetry::started(telemetry, "vanilla"),
        instance,
        manager.store,
        manager.changes,
    )
}

#[cfg(test)]
mod settlement_tests {
    use super::*;
    use LogStream::{Stderr, Stdout};

    const GRAPHICS_FAILURE: &[u8] = b"<log4j:Message><![CDATA[Setting user: session-secret]]></log4j:Message>\n<log4j:Message><![CDATA[LWJGL Version: 3.3.1 build 7]]></log4j:Message>\n<log4j:Message><![CDATA[Failed to create window: ]]></log4j:Message>\n<log4j:Throwable><![CDATA[enh$a: GLFW error 65542: WGL: The driver does not appear to support OpenGL\n\tat org.lwjgl.glfw.GLFW.nglfwCreateWindow(GLFW.java:2024)\n]]></log4j:Throwable>\n";
    const FORGE_GRAPHICS_FAILURE: &[u8] = concat!(
        "[LWJGL] GLFW_API_UNAVAILABLE error\n",
        "<log4j:Message><![CDATA[[org.lwjgl.glfw.GLFWErrorCallback$1:invoke:106]: Stacktrace :]]></log4j:Message>\n",
        "<log4j:Message><![CDATA[[org.lwjgl.glfw.GLFWErrorCallback$1:invoke:110]: cpw.mods.modlauncher.TransformationServiceDecorator.onInitialize(TransformationServiceDecorator.java:68)]]></log4j:Message>\n",
        "<log4j:Message><![CDATA[[java.lang.ThreadGroup:uncaughtException:1052]: java.lang.RuntimeException: Failed to create the GLFW window]]></log4j:Message>\n",
    ).as_bytes();

    const POST_RENDER: &[u8] =
        b"########## GL ERROR ##########\r\n@ Post render\r\n1280: Invalid enum\r\n";

    const PIXEL_FAILURE: &[u8] =
        b"Setting user: session-secret\norg.lwjgl.LWJGLException: Pixel format not accelerated\n";

    const SWAP_INTERVAL: &[u8] = concat!(
        "Setting user: session-secret\nDescription: Initializing game\n\n",
        "org.lwjgl.opengl.OpenGLException: Invalid enum (1280)\n",
        "\tat org.lwjgl.opengl.Util.checkGLError(Util.java:59)\n",
        "\tat org.lwjgl.opengl.WindowsContextImplementation.setSwapInterval(WindowsContextImplementation.java:113)\n",
    ).as_bytes();

    fn collect(version: &str, output: &[u8], stream: LogStream) -> LogCollector {
        let secrets = ["session-secret", "enh$a", "Post render"].map(str::to_owned);
        let mut logs = LogCollector::for_version(secrets.into(), version);
        for chunk in output.chunks(31) {
            logs.push(stream, chunk);
        }
        logs.finish_stream(LogStream::Stdout);
        logs.finish_stream(LogStream::Stderr);
        logs
    }

    fn ended(logs: &LogCollector, version: &str, code: i32) -> SessionOutcome {
        SettledProcess::ChildExited {
            facts: SessionExitFacts {
                exit_code: Some(code),
                was_running: logs.evidence().boot_observed,
                ..Default::default()
            },
            startup_stalled: false,
        }
        .outcome(version, logs)
    }

    fn read_back(
        outcome: &SessionOutcome,
        version: &str,
        code: i32,
        logs: &LogCollector,
    ) -> LaunchProofRecord {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        let reports = LaunchReportStore::new(storage).unwrap();
        let report = LaunchProofRecord::from_session(SessionReportInput {
            session_id: "5e78e914-6048-4497-b550-6854ab586420".into(),
            instance_id: "3e6fa5da-7b17-47f8-b7fd-0a610923d951".into(),
            version_id: version.into(),
            launched_at: "2026-10-13T09:00:00.000Z".into(),
            ended_at: "2026-10-13T09:00:05.000Z".into(),
            outcome: outcome.clone(),
            entries: logs.entries(),
            exit_code: Some(code),
            boot_duration_ms: logs.evidence().boot_observed.then_some(1),
            logs_dropped: 0,
        });
        reports
            .record(report.clone(), &Redactor::new(Vec::new()))
            .unwrap();
        reports.get(&report.session_id).unwrap().unwrap()
    }

    #[test]
    fn graphics_startup_failures_survive_redaction_and_report_readback() {
        for (stream, output, exit_code, boot_observed, version, redacted) in [
            (Stdout, GRAPHICS_FAILURE, 0, true, "1.20.1", true),
            (Stdout, SWAP_INTERVAL, -1, true, "1.7.2", true),
            (Stderr, PIXEL_FAILURE, -1, true, "13w23b", true),
            (Stdout, b"Setting user: session-secret\nDescription: Initializing game\n\norg.lwjgl.LWJGLException: Pixel format not accelerated\n", -1, true, "1.7.1", true),
            (Stdout, POST_RENDER, 0, false, "a1.2.6", true),
            (Stdout, POST_RENDER, 0, false, "b1.3_01", true),
            (Stdout, b"org.lwjgl.LWJGLException: Pixel format not accelerated\norg.lwjgl.LWJGLException: Pixel format not accelerated\n", 0, false, "1.0", false),
            (Stdout, FORGE_GRAPHICS_FAILURE, 1, false, "1.16.5", false),
        ] {
            let logs = collect(version, output, stream);
            assert_eq!(logs.evidence().boot_observed, boot_observed);
            assert!(logs.outputs_drained());
            let outcome = ended(&logs, version, exit_code);
            assert_eq!(
                serde_json::to_value(&outcome).unwrap(),
                serde_json::json!({
                    "kind": "failed",
                    "reason": "startup_failed",
                    "failure_class": "graphics_unavailable"
                })
            );
            let saved = read_back(&outcome, version, exit_code, &logs);
            assert_eq!(saved.session_outcome, outcome);
            let saved_wire = serde_json::to_string(&saved).unwrap();
            assert!(!saved_wire.contains("session-secret") && !saved_wire.contains("enh$a"));
            assert_eq!(
                saved
                    .logs
                    .iter()
                    .any(|line| line.text.contains("***")),
                redacted
            );
        }
    }

    #[test]
    fn benign_xml_warnings_stay_clean() {
        for (version, output) in [
            ("1.20.1", SWAP_INTERVAL),
            ("1.7.1", b"Description: Initializing game\nother\norg.lwjgl.LWJGLException: Pixel format not accelerated\n"),
            ("1.7", &SWAP_INTERVAL[..SWAP_INTERVAL.len() - 3]),
            ("b1.6", POST_RENDER),
            ("a1.2.6-custom", POST_RENDER),
            ("1.20.1", POST_RENDER),
            ("a1.2.6", b"@ Post render\n1280: Invalid enum\n"),
            (
                "b1.3_01",
                b"########## GL ERROR ##########\n@ Post render\n",
            ),
        ] {
            let logs = collect(version, output, Stdout);
            assert!(logs.evidence().failure_classes.is_empty());
        }
        for output in [
            b"org.lwjgl.LWJGLException: Pixel format not accelerated\nSetting user: player\n".as_slice(),
            b"<log4j:Message><![CDATA[LWJGL Version: 3.3.1 build 7]]></log4j:Message>\n<log4j:Message><![CDATA[Failed to connect to authentication server]]></log4j:Message>\n<log4j:Throwable><![CDATA[java.net.ConnectException: Connection refused\n\tat com.mojang.authlib.HttpAuthenticationService.performPostRequest(HttpAuthenticationService.java:82)\n]]></log4j:Throwable>\n".as_slice(),
            b"<log4j:Message><![CDATA[LWJGL Version: 3.3.1 build 7]]></log4j:Message>\n<log4j:Message><![CDATA[Failed to create window: ]]></log4j:Message>\n<log4j:Message><![CDATA[GLFW error 65542: WGL: The driver does not appear to support OpenGL]]></log4j:Message>\n\tat org.lwjgl.glfw.GLFW.nglfwCreateWindow(GLFW.java:2024)\n".as_slice(),
        ] {
            let logs = collect("1.20.1", output, Stdout);
            assert!(logs.evidence().failure_classes.is_empty());
            let wire = serde_json::to_value(ended(&logs, "1.20.1", 0)).unwrap();
            assert_eq!(wire["kind"], "clean");
            assert_eq!(wire["reason"], "external_user_closed");
            assert!(wire["failure_class"].is_null());
        }
        for (version, code) in [("13w23b", 0), ("13w23b", 1), ("13w23b-custom", -1)] {
            let logs = collect(version, PIXEL_FAILURE, Stderr);
            assert_ne!(
                ended(&logs, version, code).failure_class,
                Some(FailureClass::GraphicsUnavailable)
            );
        }
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use crate::launch::supervise::{Blame, finish_without_process, supervise};
    use tokio::process::Command;

    pub(in crate::launch) async fn native_fixture() -> (
        tempfile::TempDir,
        axial_minecraft::managed_path::ManagedLibraryTestAuthority,
        Arc<crate::install::vanilla::PreparedNatives>,
    ) {
        use sha1::{Digest, Sha1};
        use std::io::Write;
        let root =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let authority =
            axial_minecraft::managed_path::ManagedLibraryTestAuthority::open(root.path()).unwrap();
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file(
                "fixture-native.bin",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(b"owned native fixture").unwrap();
        let archive = archive.finish().unwrap().into_inner();
        std::fs::create_dir_all(root.path().join("libraries/fixture")).unwrap();
        std::fs::write(root.path().join("libraries/fixture/native.jar"), &archive).unwrap();
        let version = serde_json::from_value(serde_json::json!({
            "id": "fixture", "libraries": [{
                "name": "fixture:native:1",
                "natives": {"osx":"fixture-native", "linux":"fixture-native", "windows":"fixture-native"},
                "downloads": {"classifiers":{"fixture-native":{
                    "path":"fixture/native.jar", "sha1":hex::encode(Sha1::digest(&archive)),
                    "size":archive.len(), "url":"https://invalid.example/native.jar"
                }}}
            }]
        })).unwrap();
        let natives = crate::install::vanilla::prepare_natives_for_test(
            authority.operation(),
            root.path(),
            &version,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        (root, authority, Arc::new(natives))
    }

    fn entry(telemetry: Option<Arc<Telemetry>>) -> Arc<SessionEntry> {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(crate::storage::SCHEMA).unwrap();
        entry_for_instance(storage, telemetry, InstanceId::new(), None)
    }

    async fn follow(
        process: OwnedProcess,
        output: Output,
        entry: &Arc<SessionEntry>,
        natives: Option<Arc<crate::install::vanilla::PreparedNatives>>,
        is_prepared: bool,
    ) -> Blame {
        let token = CancellationToken::new();
        let end = supervise(process, output, entry, natives, &token, is_prepared).await;
        let end = end.expect("nobody closes Axial");
        entry.finish(end.process).await;
        end.blame
    }

    /// Plays a script as the game. The task tells what is to blame for that start.
    async fn play(
        entry: &Arc<SessionEntry>,
        script: &str,
        argument: Option<&std::path::Path>,
        natives: Option<Arc<crate::install::vanilla::PreparedNatives>>,
    ) -> tokio::task::JoinHandle<Blame> {
        play_as(entry, script, argument, natives, false).await
    }

    async fn play_as(
        entry: &Arc<SessionEntry>,
        script: &str,
        argument: Option<&std::path::Path>,
        natives: Option<Arc<crate::install::vanilla::PreparedNatives>>,
        is_prepared: bool,
    ) -> tokio::task::JoinHandle<Blame> {
        let library = tempfile::tempdir().unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script, "game-fixture"]).args(argument);
        let session = entry.current().session_id;
        let output = Output::create(library.path(), &session, &mut command);
        let Ok(process) = OwnedProcess::start(command) else {
            panic!("fixture spawn");
        };
        entry.process_started(&process, "original").await;
        let entry = entry.clone();
        let worker = tokio::spawn(async move {
            let blame = follow(process, output, &entry, natives, is_prepared).await;
            let left = std::fs::read_dir(library.path().join("output")).unwrap();
            assert_eq!(left.count(), 0, "the printed files go with the session");
            blame
        });
        come_round().await;
        worker
    }

    async fn has_printed(entry: &SessionEntry) {
        let printed = async {
            while !entry.lock().logs.has_entries() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let deadline = Duration::from_secs(5);
        tokio::time::timeout(deadline, printed).await.unwrap();
    }

    /// Lets the supervisor come round while the time stands still.
    async fn come_round() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_crash_soon_after_the_start_counts_as_a_failed_launch() {
        for (script, blame) in [
            ("exit 1", Blame::Everything),
            ("echo 'Setting user: Player'; exit 1", Blame::Everything),
            ("echo 'Setting user: Player'; exit 0", Blame::Nothing),
            (
                "echo 'Failed to initialize graphics window with current settings.'; exit 1",
                Blame::Nothing,
            ),
        ] {
            let ended = play(&entry(None), script, None, None).await;
            assert_eq!(ended.await.unwrap(), blame, "{script}");
        }
    }

    #[tokio::test]
    async fn ending_a_stuck_start_puts_the_blame_on_its_preparation() {
        use super::super::outcome::SessionExitReason::*;
        use Blame::{Everything, Nothing, Preparation};
        let created = "Setting user: Player";
        let gave_up = "Exception in thread \"main\" java.lang.SecurityException";
        let loaded = &format!("Sound engine started\n{gave_up}");
        let lacks_window = "Failed to initialize graphics window with current settings.";
        for (is_prepared, printed, silent, is_forced, reason, blame) in [
            (true, created, 50, false, StartupStalled, Preparation),
            (true, created, 400, true, StartupStalled, Preparation),
            (true, created, 40, false, LauncherStopped, Nothing),
            (true, created, 40, true, CrashedAfterBoot, Everything),
            (true, gave_up, 1, false, LauncherStopped, Preparation),
            (true, gave_up, 40, true, CrashedBeforeBoot, Preparation),
            (false, gave_up, 50, false, LauncherStopped, Nothing),
            (true, loaded, 50, false, LauncherStopped, Nothing),
            (true, lacks_window, 50, false, LauncherStopped, Nothing),
        ] {
            let entry = entry(None);
            let script = format!("echo '{printed}'; exec sleep 120");
            let worker = play_as(&entry, &script, None, None, is_prepared).await;
            has_printed(&entry).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(silent)).await;
            come_round().await;
            if is_forced {
                let pid = i32::try_from(entry.current().pid.unwrap()).unwrap();
                // SAFETY: this PID is the fixture's own child, which is not reaped yet.
                assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
            } else {
                entry.stop();
            }
            tokio::time::resume();
            assert_eq!(worker.await.unwrap(), blame, "{printed}, {silent}");
            assert_eq!(entry.current().outcome.unwrap().reason, reason);
            let is_from_outside = is_forced && reason != StartupStalled;
            assert_eq!(entry.lock().is_ended_from_outside, is_from_outside);
        }
    }

    async fn finish_watchdog_fixture(
        entry: &SessionEntry,
        worker: tokio::task::JoinHandle<Blame>,
        reason: super::super::outcome::SessionExitReason,
    ) {
        tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .expect("watchdog settlement deadline")
            .unwrap();
        let snapshot = entry.current();
        assert_eq!(snapshot.phase, SessionPhase::Exited);
        assert!(snapshot.tree_settled && snapshot.output_drained);
        assert!(!snapshot.process_alive && !snapshot.stop_allowed);
        let outcome = snapshot.outcome.unwrap();
        assert_eq!(outcome.reason, reason);
        assert_eq!(
            entry
                .store
                .reports
                .get(&snapshot.session_id)
                .unwrap()
                .unwrap()
                .session_outcome,
            outcome,
        );
    }

    #[tokio::test]
    async fn a_game_that_is_silent_for_minutes_may_still_come_up() {
        use super::super::outcome::SessionExitReason;
        let root = tempfile::tempdir().unwrap();
        let loaded = root.path().join("loaded");
        let entry = entry(None);
        let script = "until [ -e \"$1\" ]; do sleep 0.05; done; echo 'Setting user: Player'";
        let worker = play(&entry, script, Some(&loaded), None).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(180)).await;
        come_round().await;
        assert_eq!(entry.current().phase, SessionPhase::Starting);
        assert!(entry.current().process_alive && entry.current().stop_allowed);
        tokio::time::resume();
        std::fs::write(&loaded, "").unwrap();
        assert_eq!(worker.await.unwrap(), Blame::Nothing);
        let outcome = entry.current().outcome.unwrap();
        assert_eq!(outcome.reason, SessionExitReason::ExternalUserClosed);
    }

    #[tokio::test]
    async fn startup_watchdog_accepts_ordinary_output_and_keeps_playing_after_sixty_seconds() {
        use super::super::outcome::SessionExitReason;
        let entry = entry(None);
        let script = "sleep 120 & printf 'ordinary startup output\\n'; wait";
        let worker = play(&entry, script, None, None).await;
        has_printed(&entry).await;
        let group = i32::try_from(entry.current().pid.unwrap()).unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(29)).await;
        come_round().await;
        assert_eq!(entry.current().view_model.state_id, "starting");
        assert!(!entry.current().view_model.playing);
        tokio::time::advance(Duration::from_secs(2)).await;
        come_round().await;
        let snapshot = entry.current();
        assert_eq!(snapshot.phase, SessionPhase::Running);
        assert_eq!(snapshot.view_model.state_id, "running");
        assert_eq!(snapshot.view_model.label, "Playing");
        assert!(snapshot.view_model.playing);
        assert!(!snapshot.boot_observed);
        tokio::time::advance(Duration::from_secs(30)).await;
        come_round().await;
        assert_eq!(entry.current().phase, SessionPhase::Running);
        assert!(entry.current().view_model.playing && entry.current().process_alive);
        assert!(!worker.is_finished());
        entry.stop();
        tokio::time::resume();
        finish_watchdog_fixture(&entry, worker, SessionExitReason::StartupStalled).await;
        assert!(!entry.current().boot_observed);
        assert!(
            entry
                .store
                .reports
                .get(&entry.current().session_id)
                .unwrap()
                .unwrap()
                .logs
                .iter()
                .any(|line| line.text == "ordinary startup output"),
        );
        // SAFETY: the group belongs to the fixture and signal zero only probes it.
        assert_eq!(unsafe { libc::kill(-group, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[tokio::test]
    async fn a_game_whose_log_cannot_be_kept_is_played_all_the_same() {
        use super::super::outcome::SessionExitReason;
        let entry = entry(None);
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo unseen; exec sleep 120"]);
        let output = Output::create(std::path::Path::new("/nowhere"), "game", &mut command);
        let Ok(process) = OwnedProcess::start(command) else {
            panic!("fixture spawn");
        };
        entry.process_started(&process, "original").await;
        let worker = tokio::spawn({
            let entry = entry.clone();
            async move { follow(process, output, &entry, None, false).await }
        });
        come_round().await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        come_round().await;
        assert_eq!(entry.current().phase, SessionPhase::Running);
        entry.stop();
        tokio::time::resume();
        finish_watchdog_fixture(&entry, worker, SessionExitReason::LauncherStopped).await;
    }

    #[tokio::test]
    async fn startup_watchdog_accepts_boot_observed_before_the_deadline() {
        use super::super::outcome::SessionExitReason;
        let entry = entry(None);
        let worker = play(&entry, "exec sleep 120", None, None).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(29)).await;
        entry.output(LogStream::Stdout, Some(b"Initializing LWJGL OpenAL\n"));
        assert!(!entry.current().boot_observed);
        entry.output(LogStream::Stdout, Some(b"  OpenAL initialized.\r\n"));
        tokio::time::advance(Duration::from_secs(2)).await;
        come_round().await;
        let snapshot = entry.current();
        assert_eq!(snapshot.phase, SessionPhase::Running);
        assert!(snapshot.boot_observed && snapshot.process_alive);
        entry.stop();
        tokio::time::resume();
        finish_watchdog_fixture(&entry, worker, SessionExitReason::LauncherStopped).await;
    }

    #[tokio::test]
    async fn startup_watchdog_and_stop_preserve_the_first_accepted_cause() {
        use super::super::outcome::SessionExitReason::{LauncherStopped, StartupFailed};
        for expected in [LauncherStopped, StartupFailed] {
            let entry = entry(None);
            let worker = play(&entry, "exec sleep 120", None, None).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(29)).await;
            if expected == LauncherStopped {
                entry.stop();
            } else {
                let error = b"org.lwjgl.LWJGLException: Pixel format not accelerated\n";
                entry.output(LogStream::Stderr, Some(error));
                entry.output(LogStream::Stderr, Some(error));
            }
            tokio::time::advance(Duration::from_secs(2)).await;
            come_round().await;
            let phase = entry.current().phase;
            if expected != LauncherStopped {
                entry.stop();
                entry.output(
                    LogStream::Stdout,
                    Some(b"LWJGL Version: late boot output\n"),
                );
            }
            tokio::time::resume();
            finish_watchdog_fixture(&entry, worker, expected).await;
            assert!(!matches!(
                phase,
                SessionPhase::Starting | SessionPhase::Running
            ));
        }
    }

    async fn recency_fixture() -> (crate::testing::Fixture, RegisteredInstance) {
        let fixture = crate::testing::Fixture::new();
        let instance = fixture.create_instance("Launch recency").await;
        let admitted = fixture.directories.admit(&instance.id).unwrap();
        (fixture, admitted)
    }

    async fn start_recency_fixture(
        instance: RegisteredInstance,
        storage: Arc<MetadataStore>,
        script: &str,
    ) -> (
        Arc<SessionEntry>,
        SessionManager,
        tokio::task::JoinHandle<Blame>,
    ) {
        let manager = SessionManager::new(TaskOwner::new(2), storage.clone()).unwrap();
        let id = instance.record().instance.id.clone();
        let mut entry = entry_for_instance(storage, None, id, Some(instance));
        Arc::get_mut(&mut entry).unwrap().changes = manager.changes.clone();
        let snapshot = entry.current();
        {
            let mut registry = manager.registry.lock().unwrap();
            registry
                .current
                .insert(snapshot.instance_id, snapshot.session_id.clone());
            registry.sessions.insert(snapshot.session_id, entry.clone());
        }
        let worker = play(&entry, script, None, None).await;
        (entry, manager, worker)
    }

    #[tokio::test]
    async fn successful_startup_recency_survives_shutdown_and_reopen_without_duplicate_writes() {
        use crate::instances::directory::Registry;
        let (fixture, admitted) = recency_fixture().await;
        let before = admitted.record().clone();
        let registry = Registry::new(fixture.storage.clone());
        assert!(registry.last_instance_id().unwrap().is_none());
        let (entry, manager, worker) = start_recency_fixture(
            admitted,
            fixture.storage.clone(),
            "printf '[Render thread/INFO]: LWJGL Version: 3.3.3\\n'; sleep 30",
        )
        .await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while registry
                .get_live(&before.instance.id)
                .unwrap()
                .instance
                .revision
                == before.instance.revision
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let launched_at = entry.current().launched_at;
        manager.stop_all().await;
        worker.await.unwrap();
        drop((entry, manager, registry));

        let fixture = crate::testing::Fixture::builder().reopen(fixture);
        let registry = Registry::new(fixture.storage.clone());
        let stored = registry.get_live(&before.instance.id).unwrap();
        assert_eq!(stored.instance.last_played_at, launched_at);
        assert_eq!(
            registry.last_instance_id().unwrap(),
            Some(before.instance.id.clone())
        );
        assert_eq!(stored.instance.revision, before.instance.revision + 1);
        assert_eq!(stored.instance.settings, before.instance.settings);
    }

    #[tokio::test]
    async fn failed_startup_preserves_prior_recency_after_reopen() {
        use crate::instances::directory::Registry;
        let (fixture, admitted) = recency_fixture().await;
        let before = admitted.record().clone();
        let (entry, manager, worker) = start_recency_fixture(
            admitted,
            fixture.storage.clone(),
            "printf 'early failure\\n' >&2; exit 1",
        )
        .await;
        tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap();
        manager.stop_all().await;
        assert!(!entry.current().boot_observed);
        drop((entry, manager));

        let fixture = crate::testing::Fixture::builder().reopen(fixture);
        let registry = Registry::new(fixture.storage.clone());
        assert_eq!(registry.get_live(&before.instance.id).unwrap(), before);
        assert!(registry.last_instance_id().unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_recency_write_is_atomic_and_does_not_block_shutdown_or_retry_later() {
        use crate::{instances::directory::Registry, storage::StorageError};
        let (fixture, admitted) = recency_fixture().await;
        let storage = fixture.storage.clone();
        let before = admitted.record().clone();
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                tx.execute_batch(
                    "CREATE TRIGGER reject_launch_recency BEFORE UPDATE ON instance_selection
                     BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let (entry, manager, worker) = start_recency_fixture(
            admitted,
            storage.clone(),
            "printf '[Render thread/INFO]: LWJGL Version: 3.3.3\\n'; sleep 0.2; printf 'after-startup\\n'; sleep 30",
        )
        .await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let observed = entry
                    .state
                    .lock()
                    .unwrap()
                    .logs
                    .entries()
                    .iter()
                    .any(|line| line.text.contains("after-startup"));
                if observed {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                tx.execute_batch("DROP TRIGGER reject_launch_recency;")?;
                Ok(())
            })
            .unwrap();
        manager.stop_all().await;
        worker.await.unwrap();
        let registry = Registry::new(storage);
        assert_eq!(registry.get_live(&before.instance.id).unwrap(), before);
        assert!(registry.last_instance_id().unwrap().is_none());
        assert_eq!(entry.current().phase, SessionPhase::Exited);
    }

    #[tokio::test]
    async fn a_destination_is_remembered_once_a_game_came_up_there() {
        let (fixture, admitted) = recency_fixture().await;
        let id = admitted.record().instance.id.clone();
        let world = |name: &str| QuickPlay::World { name: name.into() };
        let server = QuickPlay::Server {
            address: "example.org".into(),
        };
        for (target, script) in [
            (world("Valley"), "echo 'Setting user: Player'"),
            (server.clone(), "echo 'Setting user: Player'"),
            (world("Did not come up"), "exit 0"),
        ] {
            let instance = Some(admitted.clone());
            let entry = entry_for_instance(fixture.storage.clone(), None, id.clone(), instance);
            entry.lock().game.quick_play = Some(target);
            play(&entry, script, None, None).await.await.unwrap();
        }
        let games = GameStore::new(fixture.storage.clone());
        assert_eq!(
            games.targets(&id, "1.21.1").unwrap(),
            [world("Valley"), server]
        );
        assert!(games.targets(&id, "1.21.2").unwrap().is_empty());
    }

    #[test]
    #[ignore = "the game of the next test"]
    fn a_game_that_runs() {
        // The test runner has begun a line of its own.
        println!("\nThe game runs");
        std::thread::sleep(Duration::from_secs(60));
    }

    /// Axial can close before its games do. The next one goes on with those that
    /// still run and forgets the others.
    #[tokio::test]
    async fn a_game_that_outlived_axial_is_taken_back_and_can_be_stopped() {
        let fixture = crate::testing::Fixture::new();
        let store = GameStore::new(fixture.storage.clone());
        let printed = |log: &[LogEntry]| log.iter().any(|line| line.text == "The game runs");
        let java = fixture.root.path().join("java");
        std::fs::copy(std::env::current_exe().unwrap(), &java).unwrap();
        let mut left = Vec::new();
        for (name, known) in [("Known", true), ("Ended before the record", false)] {
            let instance = fixture.create_instance(name).await;
            let admitted = fixture.directories.admit(&instance.id).unwrap();
            let folder = admitted.game_directory().read_projection().unwrap();
            let library = admitted.generation().read_projection().unwrap();
            let mut game = Game {
                session_id: uuid::Uuid::new_v4().to_string(),
                instance_id: instance.id,
                version_id: "1.21.1".into(),
                launched_at: crate::timestamp::millis(time::UtcDateTime::now()),
                scenario: Default::default(),
                quick_play: None,
                process: None,
            };
            let mut command = Command::new(&java);
            command
                .args(["--ignored", "--nocapture", "--exact"])
                .arg("launch::session::tests::a_game_that_runs")
                .current_dir(folder);
            Output::create(&library, &game.session_id, &mut command);
            let Ok(mut process) = OwnedProcess::start(command) else {
                panic!("fixture spawn");
            };
            process.outlive_owner();
            let identity = ProcessIdentity::of(process.pid().unwrap()).unwrap();
            game.process = known.then(|| GameProcess {
                identity: identity.unwrap(),
                started_at_ms: 1,
                runtime: None,
            });
            store.save(&game).unwrap();
            left.push((game, process.pid()));
        }
        let mut ended = left[0].0.clone();
        ended.session_id = uuid::Uuid::new_v4().to_string();
        ended.process.as_mut().unwrap().identity = serde_json::from_value(serde_json::json!({
            "pid": left[1].1, "started": "another start"
        }))
        .unwrap();
        store.save(&ended).unwrap();

        let follow = |tasks: &TaskOwner| {
            let sessions = SessionManager::new(tasks.clone(), fixture.storage.clone()).unwrap();
            sessions.take_back(&fixture.directories).unwrap();
            sessions
        };
        let closing = TaskOwner::new(4);
        assert_eq!(follow(&closing).snapshots().len(), 2);
        closing.shutdown(Duration::from_secs(5)).await.unwrap();
        let sessions = follow(&TaskOwner::new(4));
        assert_eq!(sessions.snapshots().len(), 2);
        for (game, pid) in &left {
            let session = sessions.snapshot(&game.instance_id).unwrap();
            assert_eq!(session.session_id, game.session_id);
            assert_eq!((session.pid, session.view_model.playing), (*pid, true));
            assert!(fixture.directories.admit(&game.instance_id).is_err());
            // What it printed before and after is one log.
            tokio::time::timeout(Duration::from_secs(5), async {
                while !printed(&sessions.logs(&game.instance_id)) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(
            sessions
                .snapshot(&left[0].0.instance_id)
                .unwrap()
                .started_at_ms,
            Some(1)
        );
        sessions.stop_all().await;
        for (game, _) in &left {
            fixture.directories.admit(&game.instance_id).unwrap();
            let report = sessions.store.reports.get(&game.session_id).unwrap();
            let report = report.unwrap();
            assert_eq!(report.session_outcome.kind, SessionOutcomeKind::Stopped);
            assert!(printed(&report.logs));
        }
        assert!(store.all().unwrap().is_empty());
    }

    #[tokio::test]
    async fn attempt_telemetry_is_consent_gated_and_startup_completion_is_once_only() {
        let telemetry = Telemetry::configured_for_test();
        let disabled = LaunchAttemptTelemetry::started(Some(telemetry.clone()), "fabric");
        disabled.failure(Some(TelemetryErrorKind::LaunchSpawnFailed));
        assert!(telemetry.queued_events_for_test().is_empty());
        telemetry
            .consent_change()
            .await
            .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
        let attempt = LaunchAttemptTelemetry::started(Some(telemetry.clone()), "fabric");
        attempt.observe_startup(false, false, Duration::from_secs(60));
        attempt.observe_startup(false, true, Duration::from_secs(29));
        assert_eq!(
            telemetry.queued_events_for_test(),
            vec![TelemetryEvent::LaunchStarted {
                loader: Some(TelemetryLoader::Fabric)
            }]
        );
        attempt.observe_startup(false, true, Duration::from_secs(30));
        attempt.observe_startup(true, true, Duration::from_secs(31));
        attempt.failure(Some(TelemetryErrorKind::LaunchStartupFailed));
        assert_eq!(
            telemetry.queued_events_for_test(),
            vec![
                TelemetryEvent::LaunchStarted {
                    loader: Some(TelemetryLoader::Fabric)
                },
                TelemetryEvent::LaunchCompleted {
                    loader: Some(TelemetryLoader::Fabric),
                    outcome: TelemetryLaunchOutcome::Success
                },
            ]
        );
    }

    #[tokio::test]
    async fn preboot_exit_emits_one_startup_failure_but_user_stop_has_no_error_event() {
        let telemetry = Telemetry::configured_for_test();
        telemetry
            .consent_change()
            .await
            .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
        let failed = entry(Some(telemetry.clone()));
        let script = "printf 'early failure\\n' >&2; exit 1";
        let ended = play(&failed, script, None, None).await;
        assert_eq!(ended.await.unwrap(), Blame::Everything);
        let stopped = entry(Some(telemetry.clone()));
        finish_without_process(&stopped, true, None).await;
        assert_eq!(
            telemetry.queued_events_for_test(),
            vec![
                TelemetryEvent::LaunchStarted {
                    loader: Some(TelemetryLoader::Vanilla)
                },
                TelemetryEvent::LaunchCompleted {
                    loader: Some(TelemetryLoader::Vanilla),
                    outcome: TelemetryLaunchOutcome::Failure
                },
                TelemetryEvent::ErrorCaptured {
                    kind: TelemetryErrorKind::LaunchStartupFailed
                },
                TelemetryEvent::LaunchStarted {
                    loader: Some(TelemetryLoader::Vanilla)
                },
                TelemetryEvent::LaunchCompleted {
                    loader: Some(TelemetryLoader::Vanilla),
                    outcome: TelemetryLaunchOutcome::Stopped
                },
            ]
        );
    }

    #[tokio::test]
    async fn real_output_is_drained_and_persisted_before_terminal_state() {
        let telemetry = Telemetry::configured_for_test();
        telemetry
            .consent_change()
            .await
            .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
        let (_root, _authority, natives) = native_fixture().await;
        let native_path = natives.path().to_owned();
        let entry = entry(Some(telemetry.clone()));
        let script = "printf '[Render thread/INFO]: LWJGL Version: 3.3.3\\n'; printf 'session-secret\\n' >&2";
        play(&entry, script, None, Some(natives))
            .await
            .await
            .unwrap();
        let snapshot = entry.current();
        assert_eq!(snapshot.phase, SessionPhase::Exited);
        assert!(snapshot.tree_settled && snapshot.output_drained && snapshot.boot_observed);
        assert!(
            !native_path.exists(),
            "terminal state must follow exact native cleanup"
        );
        assert_eq!(
            telemetry.queued_events_for_test(),
            vec![
                TelemetryEvent::LaunchStarted {
                    loader: Some(TelemetryLoader::Vanilla)
                },
                TelemetryEvent::LaunchCompleted {
                    loader: Some(TelemetryLoader::Vanilla),
                    outcome: TelemetryLaunchOutcome::Success
                },
            ]
        );
        let reports = &entry.store.reports;
        let report = reports.get(&snapshot.session_id).unwrap().unwrap();
        assert!(report.boot_duration_ms.is_some());
        assert!(report.logs.iter().any(|entry| entry.text.contains("LWJGL")));
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("session-secret")
        );
    }
}
