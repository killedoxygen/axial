//! Every installation, one at a time. The queue is stored: after a restart an
//! interrupted installation runs again and skips each file that is already right.

pub use super::artifacts::InstalledVersionReceipt;
use super::{
    artifacts::{self, ActivatedVersion, VersionInspection},
    model::*,
};
use crate::{
    content::{
        catalog::ContentService,
        install::{ContentMutations, MutationError},
        model::{CanonicalId, ContentKind},
    },
    instances::{model::InstanceId, setup::SetupWork},
    library::{GenerationPin, LibraryLifecycle},
    public::{OperationId, Tone},
    storage::{
        MetadataStore, Migration, StorageError,
        rusqlite::{self, OptionalExtension, params},
    },
    tasks::{ArtifactKey, CancellationToken, Exclusions, ShutdownReceipt, TaskHandle, TaskOwner},
    telemetry::{Telemetry, TelemetryErrorKind, TelemetryEvent},
};
#[cfg(feature = "test-support")]
pub use axial_minecraft::download::InstallTestEndpoints;
use axial_minecraft::download::{checkpoints::DownloadDraft, has_install_space};
use axial_minecraft::loaders::{LoaderBuildRecord, LoaderError};
use axial_minecraft::managed_path::ManagedLibraryOperation;
use axial_minecraft::{
    DownloadError, DownloadProgress, KnownGoodInstallReceipt, LoaderComponentId,
    ManagedRuntimeCache,
};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkAdmission, PhysicalWorkOwner, PhysicalWorkRequest,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, task::JoinSet};

/// Failures retained for display until dismissed or superseded.
const RETAINED_FAILURES: usize = 8;
const INSPECTION: PhysicalWorkRequest = PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0);

pub const MIGRATION: Migration = Migration {
    id: "install.v1",
    sql: "
CREATE TABLE install_queue (
 id TEXT PRIMARY KEY, operation_id TEXT NOT NULL, library_id TEXT NOT NULL,
 request_json TEXT NOT NULL, target_json TEXT NOT NULL, status_json TEXT NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('queued','running','settlement_required','terminal')),
 accepted_at INTEGER NOT NULL
);
CREATE TABLE installed_versions (
 library_id TEXT NOT NULL, version_id TEXT NOT NULL,
 inventory_json TEXT NOT NULL,
 PRIMARY KEY(library_id, version_id)
);",
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InstallError {
    #[error("The install request is invalid.")]
    InvalidRequest,
    #[error("The install was not found.")]
    NotFound,
    #[error("The install queue is full. Wait for an installation to finish.")]
    AtCapacity,
    #[error("The library is unavailable.")]
    LibraryUnavailable,
    #[error("The library is in use. Wait for its current operation to finish.")]
    Busy,
    #[error("Installation metadata could not be saved.")]
    Storage,
    #[error(
        "The version is not fully installed or its files changed. Install it before launching."
    )]
    NotReady,
    #[error("Client game files are missing. Install this version before launching.")]
    ClientJarMissing,
    #[error("Client game files are corrupt. Repair this version before launching.")]
    ClientJarCorrupt,
    #[error("Installed version metadata is missing. Install this version before launching.")]
    VersionJsonMissing,
    #[error("Required libraries are missing. Install this version before launching.")]
    LibrariesMissing,
    #[error("Required libraries are corrupt. Repair this version before launching.")]
    LibrariesCorrupt,
    #[error("Asset index is missing. Install this version before launching.")]
    AssetIndexMissing,
    #[error("Asset index is corrupt. Repair this version before launching.")]
    AssetIndexCorrupt,
    #[error("The selected loader build is unavailable.")]
    LoaderUnavailable,
    #[error("Content installation is unavailable.")]
    ContentUnavailable,
    #[error(
        "Content changed or conflicts with existing files. Review the selection and try again."
    )]
    ContentConflict,
    #[error("Other installed content still needs this. Remove it too, or keep this installed.")]
    ContentRequired,
    #[error("This would stop the game from loading, so nothing was changed.")]
    ContentIncompatible,
    #[error("A downloaded file did not match its published checksum. Try again later.")]
    ContentIntegrity,
    #[error("This content is larger than Axial can install safely.")]
    ContentTooLarge,
    #[error("The content provider returned files Axial cannot install.")]
    ContentInvalid,
    #[error("Content files could not be updated. Check the instance folder and try again.")]
    ContentFiles,
    #[error("Content installation was interrupted. Review installed content before retrying.")]
    ContentInterrupted,
    #[error(
        "This installation requires publication settlement before another operation can begin."
    )]
    SettlementRequired,
    #[error("Installations are unavailable while the application is shutting down.")]
    Closed,
    #[error("Installation resolution was cancelled.")]
    Cancelled,
    #[error("No Java runtime for this version is published for this computer.")]
    RuntimeUnavailable,
    #[error("Loader preparation failed before installation could finish.")]
    LoaderProcessor,
    #[error(
        "There is not enough disk space to install this version. Free some space and try again."
    )]
    StorageFull,
    #[error("The game files could not be saved. Check the library folder and try again.")]
    Files,
    #[error("The installation was interrupted. Try again.")]
    Interrupted,
    #[error("The installation failed. Check your connection and try again.")]
    Failed,
}

/// The safe, actionable cause an installer failure carries to its settled
/// outcome. Raw provider, path and OS details never cross this boundary.
trait InstallFailureCause {
    fn cause(&self) -> InstallError;
}

impl InstallFailureCause for DownloadError {
    fn cause(&self) -> InstallError {
        match self {
            DownloadError::RuntimeUnavailableForPlatform { .. } => InstallError::RuntimeUnavailable,
            DownloadError::Cancelled => InstallError::Cancelled,
            _ if self.file_failure_class()
                == Some(axial_minecraft::DownloadFileFailureClass::StorageFull) =>
            {
                InstallError::StorageFull
            }
            DownloadError::FileOperation(_) => InstallError::Files,
            _ => InstallError::Failed,
        }
    }
}

impl InstallFailureCause for LoaderError {
    fn cause(&self) -> InstallError {
        match self {
            Self::BaseInstallFailed { error, .. } => error.cause(),
            Self::Cancelled => InstallError::Cancelled,
            Self::ArtifactMissing(_) => InstallError::LoaderUnavailable,
            Self::Io(error) if axial_minecraft::download::is_storage_full(error.kind()) => {
                InstallError::StorageFull
            }
            Self::Io(_) => InstallError::Files,
            Self::ProcessorFailed(_) => InstallError::LoaderProcessor,
            _ => InstallError::Failed,
        }
    }
}
impl From<StorageError> for InstallError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Sqlite(error) => error.into(),
            _ => Self::Storage,
        }
    }
}
impl From<rusqlite::Error> for InstallError {
    fn from(error: rusqlite::Error) -> Self {
        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
            Self::StorageFull
        } else {
            Self::Storage
        }
    }
}

#[derive(Clone)]
pub struct InstallQueue {
    inner: Arc<Inner>,
    work: PhysicalWorkOwner,
    telemetry: Option<Arc<Telemetry>>,
    content: Option<(Arc<ContentService>, Arc<ContentMutations>)>,
    #[cfg(feature = "test-support")]
    test_endpoints: Option<InstallTestEndpoints>,
    #[cfg(test)]
    loader_url: Option<url::Url>,
}
struct Inner {
    storage: Arc<MetadataStore>,
    library: LibraryLifecycle,
    exclusions: Exclusions,
    owner: TaskOwner,
    runtime: ManagedRuntimeCache,
    state: Mutex<State>,
    latest: watch::Sender<InstallQueueStateResponse>,
    events_closed: AtomicBool,
    scheduling: AtomicBool,
    observers: Mutex<Observers>,
    observer_join: tokio::sync::Mutex<()>,
    natives: super::vanilla::NativeRetention,
    inventories: artifacts::InventoryRetention,
}
struct Observers {
    closed: bool,
    tasks: JoinSet<()>,
}
struct Onboarding {
    version: String,
    downloads: std::sync::Weak<DownloadDraft>,
    _lifetime: tokio::sync::oneshot::Sender<()>,
}

struct State {
    draft: Option<Onboarding>,
    epoch: String,
    registry_revision: u64,
    revision: u64,
    queued: VecDeque<String>,
    active: Option<String>,
    entries: BTreeMap<String, Entry>,
    failures: VecDeque<InstallQueueFailureViewModel>,
    closed: bool,
}
struct Entry {
    draft: Option<Arc<DownloadDraft>>,
    request: InstallQueueRequest,
    item: InstallItem,
    status: Status,
    pin: Option<GenerationPin>,
    started_at: Option<u64>,
    cancel: CancellationToken,
    setup: Option<SetupWork>,
}

impl Entry {
    fn view(&self, id: &str) -> InstallStatusResponse {
        self.status.view(id, &self.request)
    }
}

/// One install's queue state. Display text is derived only by [`Status::view`].
#[derive(Clone)]
struct Status {
    revision: u64,
    operation_id: OperationId,
    phase: Phase,
    /// Latest event per download phase.
    progress: Vec<DownloadProgress>,
}

#[derive(Clone, Debug)]
enum Phase {
    Queued(Waiting),
    Starting,
    Running(DownloadProgress),
    SettlementRequired,
    Finished {
        outcome: InstallOutcome,
        error: Option<InstallError>,
        detail: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Waiting {
    Accepted,
    Restarted,
    Slot,
}

impl Waiting {
    const ALL: [Self; 3] = [Self::Accepted, Self::Restarted, Self::Slot];

    fn label(self) -> &'static str {
        match self {
            Self::Accepted => "Queued for installation",
            Self::Restarted => "Queued after restart",
            Self::Slot => "Waiting for an install slot",
        }
    }
}

impl Phase {
    fn is_finished(&self) -> bool {
        matches!(self, Self::Finished { .. })
    }

    fn is_settlement(&self) -> bool {
        matches!(self, Self::SettlementRequired)
    }

    /// The durable `install_queue.phase` column.
    fn column(&self) -> &'static str {
        match self {
            Self::Queued(_) => "queued",
            Self::Starting | Self::Running(_) => "running",
            Self::SettlementRequired => "settlement_required",
            Self::Finished { .. } => "terminal",
        }
    }

    fn view(&self) -> InstallProgressViewModel {
        let plain = |phase_id: &str, label: &str| InstallProgressViewModel {
            phase_id: phase_id.into(),
            label: label.into(),
            progress_pct: 0,
            terminal: false,
            failed: false,
            active_step: None,
        };
        match self {
            Self::Queued(waiting) => plain("queued", waiting.label()),
            Self::Starting => plain("starting", "Preparing install"),
            Self::SettlementRequired => {
                plain("settlement_required", "Installation requires settlement")
            }
            Self::Running(event) => {
                let label = match event.phase.as_str() {
                    "version_json" => "Preparing Minecraft",
                    "client_jar" => "Downloading Minecraft",
                    "libraries" => "Downloading libraries",
                    "assets" => "Downloading assets",
                    "java_runtime" | "java_runtime_ready" => "Preparing Java",
                    "game_publish" => "Finalizing game files",
                    "processors" => "Preparing loader",
                    "content_planning" => "Planning content changes",
                    "content_download" => "Downloading content",
                    "content_commit" => "Applying content changes",
                    _ => "Installing game files",
                };
                let percent = if event.total > 0 {
                    ((i64::from(event.current.max(0)) * 100) / i64::from(event.total)).clamp(0, 99)
                        as u8
                } else {
                    0
                };
                InstallProgressViewModel {
                    progress_pct: percent,
                    active_step: Some(InstallProgressStepViewModel {
                        phase_id: event.phase.clone(),
                        label: label.into(),
                        progress_pct: percent,
                        current: event.current,
                        total: event.total,
                    }),
                    ..plain(&event.phase, label)
                }
            }
            Self::Finished { outcome, .. } => {
                let (phase_id, label) = match outcome {
                    InstallOutcome::Succeeded => ("done", "Installation complete"),
                    InstallOutcome::Failed => ("error", "Installation failed"),
                    InstallOutcome::Cancelled => ("cancelled", "Installation cancelled"),
                    InstallOutcome::Removed => ("removed", "Removed from queue"),
                };
                InstallProgressViewModel {
                    progress_pct: if *outcome == InstallOutcome::Succeeded {
                        100
                    } else {
                        0
                    },
                    terminal: true,
                    failed: *outcome == InstallOutcome::Failed,
                    ..plain(phase_id, label)
                }
            }
        }
    }
}

impl Status {
    fn queued(operation_id: OperationId) -> Self {
        Self {
            revision: 1,
            operation_id,
            phase: Phase::Queued(Waiting::Accepted),
            progress: Vec::new(),
        }
    }

    /// Decode a non-terminal row. An interrupted content change is settled from its
    /// own journal; every other interrupted installation runs again.
    fn restore(encoded: &str, column: &str, content: bool) -> Result<Self, InstallError> {
        let view: InstallStatusResponse =
            serde_json::from_str(encoded).map_err(|_| InstallError::Storage)?;
        let phase = if column == "queued" {
            let waiting = Waiting::ALL
                .into_iter()
                .find(|waiting| waiting.label() == view.view_model.label)
                .unwrap_or(Waiting::Restarted);
            Phase::Queued(waiting)
        } else if content {
            Phase::SettlementRequired
        } else {
            Phase::Queued(Waiting::Restarted)
        };
        Ok(Self {
            revision: view.revision,
            operation_id: view.operation_id,
            phase,
            progress: Vec::new(),
        })
    }

    fn bump(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    fn finish(
        &mut self,
        outcome: InstallOutcome,
        error: Option<InstallError>,
        detail: Option<String>,
    ) {
        self.bump();
        self.phase = Phase::Finished {
            outcome,
            error,
            detail,
        };
    }

    fn view(&self, id: &str, request: &InstallQueueRequest) -> InstallStatusResponse {
        let allowed_actions = match self.phase {
            Phase::Queued(_) => vec![InstallActionViewModel::enabled(
                "remove_from_queue",
                "Remove from queue",
            )],
            Phase::Starting if !matches!(request, InstallQueueRequest::Content { .. }) => {
                vec![InstallActionViewModel::enabled("cancel", "Cancel install")]
            }
            _ => Vec::new(),
        };
        let (outcome, failure_view_model) = match &self.phase {
            Phase::Finished {
                outcome,
                error,
                detail,
            } => (
                Some(*outcome),
                error.map(|error| failure_view(error, detail.clone())),
            ),
            _ => (None, None),
        };
        InstallStatusResponse {
            revision: self.revision,
            queue_id: id.into(),
            outcome,
            allowed_actions,
            install_id: id.into(),
            operation_id: self.operation_id.clone(),
            done: self.phase.is_finished(),
            progress: self.progress.clone(),
            view_model: self.phase.view(),
            failure_view_model,
            failure_point: None,
        }
    }
}

impl InstallQueue {
    pub fn new(
        storage: Arc<MetadataStore>,
        library: LibraryLifecycle,
        exclusions: Exclusions,
        owner: TaskOwner,
        runtime: ManagedRuntimeCache,
    ) -> Result<Self, InstallError> {
        let mut state = State {
            draft: None,
            epoch: uuid::Uuid::new_v4().to_string(),
            registry_revision: 0,
            revision: 1,
            queued: VecDeque::new(),
            active: None,
            entries: BTreeMap::new(),
            failures: VecDeque::new(),
            closed: false,
        };
        let pending: Vec<(String, String, String, String, String, String)> = storage.read(|db| {
            let mut statement = db.prepare("SELECT id, library_id, request_json, target_json, status_json, phase FROM install_queue WHERE phase != 'terminal' ORDER BY accepted_at, rowid")?;
            statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)))?
                .collect::<Result<Vec<_>, _>>().map_err(InstallError::from)
        })?;
        for (id, library_id, request, item, status, phase) in pending {
            let item = serde_json::from_str::<InstallItem>(&item).ok();
            let restored = serde_json::from_str::<InstallQueueRequest>(&request)
                .ok()
                .and_then(|request| {
                    let content = matches!(request, InstallQueueRequest::Content { .. });
                    let status = Status::restore(&status, &phase, content).ok()?;
                    Some((request, status))
                });
            let (Some(item), Some((request, status))) = (&item, restored) else {
                tracing::warn!("An install in the queue could not be read and was dropped.");
                storage.transaction(|db| {
                    db.execute("DELETE FROM install_queue WHERE id=?1", [&id])?;
                    Ok::<_, InstallError>(())
                })?;
                if let Some(item) = item {
                    state.failures.push_front(queue_failure(
                        &id,
                        OperationId::new(),
                        item,
                        failure_view(InstallError::Interrupted, None),
                    ));
                }
                continue;
            };
            let item = item.clone();
            let pin = library
                .admit()
                .ok()
                .filter(|pin| pin.library_id().to_string() == library_id);
            if status.phase.is_settlement() {
                state.active = Some(id.clone());
            } else if phase == "queued" {
                state.queued.push_back(id.clone());
            } else {
                state.queued.push_front(id.clone());
            }
            state.entries.insert(
                id,
                Entry {
                    draft: None,
                    request,
                    item,
                    status,
                    pin,
                    started_at: None,
                    cancel: CancellationToken::new(),
                    setup: None,
                },
            );
        }
        let (latest, _) = watch::channel(project(&state));
        let work = axial_resource::process_physical_work();
        work.set_host_probe(crate::launch::resources::host_pressure);
        Ok(Self {
            inner: Arc::new(Inner {
                storage,
                library,
                exclusions,
                owner,
                runtime,
                state: Mutex::new(state),
                latest,
                events_closed: AtomicBool::new(false),
                scheduling: AtomicBool::new(false),
                observers: Mutex::new(Observers {
                    closed: false,
                    tasks: JoinSet::new(),
                }),
                observer_join: tokio::sync::Mutex::new(()),
                natives: super::vanilla::NativeRetention::default(),
                inventories: artifacts::InventoryRetention::default(),
            }),
            work,
            telemetry: None,
            content: None,
            #[cfg(feature = "test-support")]
            test_endpoints: None,
            #[cfg(test)]
            loader_url: None,
        })
    }

    /// Attach before sharing the queue. Consent and event bounds remain owned
    /// by telemetry; installation only reports a settled, persisted failure.
    pub fn with_telemetry(mut self, telemetry: Arc<Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn with_content(
        mut self,
        content: Arc<ContentService>,
        mutations: Arc<ContentMutations>,
    ) -> Self {
        self.content = Some((content, mutations));
        self
    }

    /// Configure the real downloader's loopback providers before sharing this
    /// queue. This acceptance-only seam cannot provide readiness or receipts.
    #[cfg(feature = "test-support")]
    pub fn with_test_endpoints(mut self, endpoints: InstallTestEndpoints) -> Self {
        self.test_endpoints = Some(endpoints);
        self
    }

    /// Compose a fixture-owned budget before sharing this queue, so unrelated
    /// tests in the same process cannot refuse its non-waiting admissions.
    #[cfg(test)]
    pub(crate) fn with_physical_work(mut self, work: PhysicalWorkOwner) -> Self {
        self.work = work;
        self
    }

    /// The physical work owner that admits this queue's inventory passes.
    pub(crate) fn physical_work(&self) -> &PhysicalWorkOwner {
        &self.work
    }

    pub fn runtime_cache(&self) -> &ManagedRuntimeCache {
        &self.inner.runtime
    }
    #[cfg(test)]
    pub(crate) fn with_loader_url(mut self, url: url::Url) -> Self {
        self.loader_url = Some(url);
        self
    }
    pub fn library(&self) -> &LibraryLifecycle {
        &self.inner.library
    }
    #[cfg(feature = "test-support")]
    pub fn draft_bytes(&self) -> Option<usize> {
        let state = self.inner.state.lock().unwrap();
        Some(state.draft.as_ref()?.downloads.upgrade()?.buffered_bytes())
    }

    /// The request owns only speculative memory. Dropping it cancels network
    /// work without touching the durable queue, checkpoints or library.
    pub async fn prepare_downloads(&self, version: String) -> Result<(), InstallError> {
        axial_minecraft::portable_path::PortableFileName::new_exact(&version)
            .map_err(|_| InstallError::InvalidRequest)?;
        let mut activity = self.work.subscribe_activity();
        let host = crate::system::capture_host();
        // Scale the one active draft with free memory, the host limit and spare scratch.
        let spare = self
            .work
            .snapshot(axial_resource::PhysicalWorkClass::Background)
            .available_scratch_bytes;
        let memory_mb = host
            .available_mb
            .map_or(32, |free| (free / 4).min(free.saturating_sub(512)));
        let budget_mb = memory_mb.min(host.capacity_mb.unwrap_or(1024) / 32);
        let budget = (budget_mb << 20).min(spare / 4 * 3);
        let draft = DownloadDraft::new(budget);
        #[cfg(feature = "test-support")]
        let draft = draft.with_test_endpoints(self.test_endpoints.clone());
        let draft = Arc::new(draft);
        let (lifetime, cancelled) = tokio::sync::oneshot::channel();
        {
            let mut state = self.inner.state.lock().expect("install queue lock");
            if state.closed || state.active.is_some() || !state.queued.is_empty() {
                return Ok(());
            }
            state.draft = Some(Onboarding {
                version: version.clone(),
                downloads: Arc::downgrade(&draft),
                _lifetime: lifetime,
            });
        }
        let pin = self
            .inner
            .library
            .admit()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let free = self.check_space(&pin)?;
        let (installed, fresh) = self.inner.storage.read(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM installed_versions WHERE library_id=?1 AND version_id=?2),
                        NOT EXISTS(SELECT 1 FROM installed_versions WHERE library_id=?1)",
                params![pin.library_id().to_string(), version], |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?))
            ).map_err(InstallError::from)
        })?;
        drop(pin);
        if installed || self.work.activity().count > 0 || self.work.under_pressure() {
            return Ok(());
        }
        // Never hold the speculative scratch permit across foreground admission.
        let Ok(Some(_memory)) = self.work.try_reserve_scratch(budget) else {
            return Ok(());
        };
        let prepare = async {
            let result = axial_minecraft::Downloader::prepare_downloads(
                &version,
                &draft,
                &self.inner.runtime,
                free,
                fresh,
            )
            .await;
            if result.is_err_and(|error| error.cause() == InstallError::StorageFull) {
                return Err(InstallError::StorageFull);
            }
            if draft.buffered_bytes() == 0 {
                return Ok(());
            }
            std::future::pending().await
        };
        tokio::select! {
            biased;
            _ = cancelled => {},
            _ = activity.changed() => {},
            _ = async {
                use axial_resource::HostPressure;
                // Refresh even when idle. LowReserve already limits the buffer
                // by available bytes and the OS still reports normal pressure.
                for _ in 0..45 {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let work = self.work.clone();
                    if !matches!(
                        tokio::task::spawn_blocking(move || work.host_pressure()).await,
                        Ok(HostPressure::Normal | HostPressure::LowReserve)
                    ) {
                        break;
                    }
                }
            } => {},
            result = prepare => return result,
        }
        Ok(())
    }

    fn check_space(&self, pin: &GenerationPin) -> Result<Option<u64>, InstallError> {
        let library = pin
            .directory()
            .map_err(|_| InstallError::LibraryUnavailable)?
            .available_bytes();
        if [library, self.inner.runtime.available_bytes()]
            .into_iter()
            .flatten()
            .any(|free| !has_install_space(free, 0))
        {
            return Err(InstallError::StorageFull);
        }
        Ok(library)
    }

    pub fn close_admission(&self) {
        let mut state = self.inner.state.lock().expect("install queue lock");
        state.closed = true;
        state.draft = None;
        publish(&self.inner, &mut state);
    }
    pub fn has_unsettled_effects(&self) -> bool {
        self.inner
            .state
            .lock()
            .expect("install queue lock")
            .active
            .is_some()
    }
    pub fn events_closed(&self) -> bool {
        self.inner.events_closed.load(Ordering::Acquire)
    }
    pub fn close_events(&self) {
        self.inner.events_closed.store(true, Ordering::Release);
        self.inner.latest.send_replace(self.snapshot());
    }

    /// Join notification and scheduling waiters after accepted work has joined.
    /// Cancellation leaves their handles here for the next shutdown caller.
    pub async fn join_observers(&self) -> Result<(), InstallError> {
        let _joining = self.inner.observer_join.lock().await;
        {
            let state = self.inner.state.lock().expect("install queue lock");
            if !state.closed || self.inner.owner.shutdown_receipt().is_none() {
                return Err(InstallError::Busy);
            }
            self.inner
                .observers
                .lock()
                .expect("install observers lock")
                .closed = true;
        }
        std::future::poll_fn(|context| {
            let mut observers = self.inner.observers.lock().expect("install observers lock");
            loop {
                match observers.tasks.poll_join_next(context) {
                    std::task::Poll::Ready(Some(result)) => observer_finished(result),
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(()),
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                }
            }
        })
        .await;
        Ok(())
    }

    // Retain this guard through work acceptance and waiter registration so a
    // just-completed worker cannot be missed by shutdown.
    fn observers(&self) -> Result<std::sync::MutexGuard<'_, Observers>, InstallError> {
        let mut observers = self.inner.observers.lock().expect("install observers lock");
        if observers.closed {
            return Err(InstallError::Closed);
        }
        while let Some(result) = observers.tasks.try_join_next() {
            observer_finished(result);
        }
        Ok(observers)
    }
    /// Call after the shared task owner joins. Queued intents remain durable for
    /// restart; their pins can be released because they never began effects.
    pub fn shutdown_queued(&self) -> Result<(), InstallError> {
        let mut state = self.inner.state.lock().expect("install queue lock");
        state.closed = true;
        if state.active.is_some() {
            return Err(InstallError::SettlementRequired);
        }
        let retained = state
            .entries
            .values_mut()
            .map(|entry| (entry.pin.take(), entry.setup.take(), entry.draft.take()))
            .collect::<Vec<_>>();
        publish(&self.inner, &mut state);
        drop(state);
        drop(retained);
        Ok(())
    }

    /// An interrupted content change keeps its queue entry; the next start settles it.
    pub fn preserve_shutdown(&self, receipt: &ShutdownReceipt) -> Result<(), InstallError> {
        if !receipt.belongs_to(&self.inner.owner) {
            return Err(InstallError::Busy);
        }
        let active = {
            let state = self.inner.state.lock().expect("install queue lock");
            let observers = self.inner.observers.lock().expect("install observers lock");
            if !state.closed || !observers.closed || !observers.tasks.is_empty() {
                return Err(InstallError::Busy);
            }
            preserved_content_instance(&state)?
        };
        let Some(instance) = active else {
            return self.shutdown_queued();
        };
        if !crate::content::install::has_pending(&self.inner.storage, &instance)? {
            return Err(InstallError::SettlementRequired);
        }
        let mut state = self.inner.state.lock().expect("install queue lock");
        if preserved_content_instance(&state)?.as_ref() != Some(&instance) {
            return Err(InstallError::SettlementRequired);
        }
        let admissions = state
            .entries
            .values_mut()
            .map(|entry| (entry.pin.take(), entry.setup.take(), entry.draft.take()))
            .collect::<Vec<_>>();
        drop(state);
        drop(admissions);
        Ok(())
    }
    pub fn snapshot(&self) -> InstallQueueStateResponse {
        project(&self.inner.state.lock().expect("install queue lock"))
    }
    /// Dismissal is shared by every client. An absent failure is already dismissed.
    pub fn dismiss_failure(&self, operation_id: &OperationId) -> InstallQueueStateResponse {
        let mut state = self.inner.state.lock().expect("install queue lock");
        let before = state.failures.len();
        state
            .failures
            .retain(|failure| &failure.operation_id != operation_id);
        if state.failures.len() != before {
            publish(&self.inner, &mut state);
        }
        project(&state)
    }
    pub(crate) fn active_count(&self) -> usize {
        let state = self.inner.state.lock().expect("install queue lock");
        state
            .entries
            .iter()
            .filter(|(id, entry)| !entry.status.phase.is_finished() && !state.queued.contains(id))
            .count()
    }
    /// Nothing installs and nothing waits to.
    pub(crate) fn is_idle(&self) -> bool {
        let state = self.inner.state.lock().expect("install queue lock");
        state
            .entries
            .values()
            .all(|entry| entry.status.phase.is_finished())
    }
    pub(crate) fn invalidate_registry(&self) {
        let mut state = self.inner.state.lock().expect("install queue lock");
        state.registry_revision = state.registry_revision.saturating_add(1);
        publish(&self.inner, &mut state);
    }
    pub fn subscribe(
        &self,
    ) -> (
        InstallQueueStateResponse,
        watch::Receiver<InstallQueueStateResponse>,
    ) {
        let state = self.inner.state.lock().expect("install queue lock");
        (project(&state), self.inner.latest.subscribe())
    }
    /// The public progress projection omits internal history and recovery data.
    pub fn progress_view(&self, id: &str) -> Result<InstallStartResponse, InstallError> {
        if !uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id) {
            return Err(InstallError::InvalidRequest);
        }
        let status = self.status(id)?;
        if status.install_id != id || status.queue_id != id {
            return Err(InstallError::Storage);
        }
        Ok(start_response(&status))
    }

    pub fn status(&self, id: &str) -> Result<InstallStatusResponse, InstallError> {
        if let Some(status) = self
            .inner
            .state
            .lock()
            .expect("install queue lock")
            .entries
            .get(id)
            .map(|entry| entry.view(id))
        {
            return Ok(status);
        }
        let encoded: Option<String> = self.inner.storage.read(|db| {
            db.query_row(
                "SELECT status_json FROM install_queue WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(InstallError::from)
        })?;
        serde_json::from_str(&encoded.ok_or(InstallError::NotFound)?)
            .map_err(|_| InstallError::Storage)
    }

    pub async fn resolve_target(
        &self,
        request: &InstallQueueRequest,
    ) -> Result<InstallItem, InstallError> {
        self.resolve_target_cancellable(request, std::future::pending())
            .await
    }

    async fn resolve_loader_record(
        &self,
        component: LoaderComponentId,
        build: &str,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<LoaderBuildRecord, InstallError> {
        #[cfg(feature = "test-support")]
        let fixture_url = if let Some(endpoints) = &self.test_endpoints {
            let Some((parsed_component, minecraft_version, _)) =
                axial_minecraft::loaders::parse_build_id(build)
            else {
                return Err(InstallError::InvalidRequest);
            };
            if component != LoaderComponentId::Fabric || parsed_component != component {
                return Err(InstallError::InvalidRequest);
            }
            Some(endpoints.fabric_builds(&minecraft_version))
        } else {
            None
        };
        #[cfg(all(test, not(feature = "test-support")))]
        let fixture_url: Option<url::Url> = None;
        #[cfg(test)]
        let fixture_url = self.loader_url.clone().or(fixture_url);
        #[cfg(any(test, feature = "test-support"))]
        let record = if let Some(url) = &fixture_url {
            if component != LoaderComponentId::Fabric {
                return Err(InstallError::InvalidRequest);
            }
            axial_minecraft::loaders::resolve_fabric_build_for_test(build, url, cancelled).await
        } else {
            axial_minecraft::loaders::resolve_build_record_for_install_cancellable(
                component, build, cancelled,
            )
            .await
        };
        #[cfg(not(any(test, feature = "test-support")))]
        let record = axial_minecraft::loaders::resolve_build_record_for_install_cancellable(
            component, build, cancelled,
        )
        .await;
        record.map_err(|error| match error {
            axial_minecraft::loaders::LoaderError::Cancelled => InstallError::Cancelled,
            _ => InstallError::LoaderUnavailable,
        })
    }

    pub(crate) async fn resolve_target_cancellable(
        &self,
        request: &InstallQueueRequest,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<InstallItem, InstallError> {
        match request {
            InstallQueueRequest::Vanilla { version_id } => {
                axial_minecraft::portable_path::PortableFileName::new_exact(version_id)
                    .map_err(|_| InstallError::InvalidRequest)?;
                Ok(InstallItem {
                    version_id: version_id.clone(),
                    loader: None,
                    content: None,
                })
            }
            InstallQueueRequest::Loader {
                component_id,
                build_id,
            } => {
                let record = self
                    .resolve_loader_record(*component_id, build_id, cancelled)
                    .await?;
                Ok(item_for_loader(&record))
            }
            InstallQueueRequest::Content {
                instance_id,
                label,
                action,
            } => {
                validate_content_request(label, action)?;
                let (_, mutations) = self
                    .content
                    .as_ref()
                    .ok_or(InstallError::ContentUnavailable)?;
                let id: InstanceId = instance_id
                    .parse()
                    .map_err(|_| InstallError::InvalidRequest)?;
                let record = mutations
                    .directories()
                    .registry()
                    .get_live(&id)
                    .map_err(|_| InstallError::NotFound)?;
                Ok(InstallItem {
                    version_id: record.instance.version_id,
                    loader: None,
                    content: Some(InstallContentItem {
                        instance_id: instance_id.clone(),
                        label: label.clone(),
                        action: action.clone(),
                    }),
                })
            }
        }
    }

    pub async fn enqueue(
        &self,
        request: InstallQueueRequest,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        self.enqueue_with_placement(request, None, false).await
    }

    pub(crate) async fn enqueue_creation(
        &self,
        request: InstallQueueRequest,
        version_id: &str,
        admission: &crate::instances::create::Admission,
        cancel: &CancellationToken,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let item = self
            .resolve_target_cancellable(&request, cancel.cancelled())
            .await?;
        if item.version_id != version_id {
            return Err(InstallError::InvalidRequest);
        }
        let pin = admission.generation().clone();
        let operation = pin
            .managed_library()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let _guard = axial_minecraft::VersionBundleReadGuard::acquire(&operation)
            .map_err(|_| InstallError::LibraryUnavailable)?;
        admission
            .validate()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        self.enqueue_resolved(request, item, pin, None, false)
    }

    pub async fn retry(
        &self,
        request: InstallQueueRequest,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let response = self.enqueue_with_placement(request, None, true).await?;
        self.settle_started(response).await
    }

    /// Asking again for an interrupted content change settles that change.
    async fn settle_started(
        &self,
        response: InstallQueueStateResponse,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let Some(id) = response
            .started_install
            .as_ref()
            .filter(|started| started.view_model.phase_id == "settlement_required")
            .map(|started| started.install_id.clone())
        else {
            return Ok(response);
        };
        self.recover_content(&id).await?;
        let mut settled = self.snapshot();
        settled.started_install = self.status(&id).ok().as_ref().map(start_response);
        Ok(settled)
    }

    pub(crate) fn has_setup_work(&self, id: &InstanceId) -> bool {
        self.inner
            .state
            .lock()
            .expect("install queue lock")
            .entries
            .values()
            .any(|entry| {
                !entry.status.phase.is_finished()
                    && entry
                        .setup
                        .as_ref()
                        .is_some_and(|work| &work.instance().record().instance.id == id)
            })
    }

    pub(crate) async fn resume_attached_setup(
        &self,
        id: &InstanceId,
    ) -> Result<Option<InstallQueueStateResponse>, InstallError> {
        self.resume_attached_setup_with_placement(id, false).await
    }

    pub(crate) async fn retry_attached_setup(
        &self,
        id: &InstanceId,
    ) -> Result<Option<InstallQueueStateResponse>, InstallError> {
        self.resume_attached_setup_with_placement(id, true).await
    }

    async fn resume_attached_setup_with_placement(
        &self,
        id: &InstanceId,
        front: bool,
    ) -> Result<Option<InstallQueueStateResponse>, InstallError> {
        let work = self
            .inner
            .state
            .lock()
            .expect("install queue lock")
            .entries
            .values()
            .filter(|entry| !entry.status.phase.is_finished())
            .filter_map(|entry| entry.setup.as_ref())
            .find(|work| &work.instance().record().instance.id == id)
            .cloned();
        match work {
            Some(work) => self
                .enqueue_setup_with_placement(work.request(), work.prerequisite(), work, front)
                .await
                .map(Some),
            None => Ok(None),
        }
    }

    pub(crate) async fn enqueue_setup_content(
        &self,
        request: InstallQueueRequest,
        prerequisite: InstallQueueRequest,
        work: SetupWork,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        self.enqueue_setup_with_placement(request, prerequisite, work, false)
            .await
    }

    pub(crate) async fn retry_setup_content(
        &self,
        request: InstallQueueRequest,
        prerequisite: InstallQueueRequest,
        work: SetupWork,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        self.enqueue_setup_with_placement(request, prerequisite, work, true)
            .await
    }

    async fn enqueue_setup_with_placement(
        &self,
        request: InstallQueueRequest,
        prerequisite: InstallQueueRequest,
        work: SetupWork,
        front: bool,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        if request != work.request() || prerequisite != work.prerequisite() {
            return Err(InstallError::InvalidRequest);
        }
        let prerequisite_item = if !self
            .has_ready_version(
                work.instance().generation(),
                &work.instance().record().instance.version_id,
            )
            .await?
        {
            Some(self.resolve_target(&prerequisite).await?)
        } else {
            None
        };
        let item = self.resolve_target(&request).await?;
        let pin = work.instance().generation().clone();
        let response = {
            let mut state = self.inner.state.lock().expect("install queue lock");
            let existing_content = state
                .entries
                .values()
                .any(|entry| !entry.status.phase.is_finished() && entry.request == request);
            let result = if front {
                self.admit_locked(&mut state, request, item, pin.clone(), Some(work), true)
                    .and_then(|id| {
                        if let Some(item) = prerequisite_item {
                            self.admit_locked(&mut state, prerequisite, item, pin, None, true)?;
                        }
                        Ok(id)
                    })
            } else {
                let prerequisite = match prerequisite_item {
                    Some(item) => self
                        .admit_locked(
                            &mut state,
                            prerequisite,
                            item,
                            pin.clone(),
                            None,
                            existing_content,
                        )
                        .map(|_| ()),
                    None => Ok(()),
                };
                prerequisite.and_then(|()| {
                    self.admit_locked(&mut state, request, item, pin, Some(work), false)
                })
            };
            publish(&self.inner, &mut state);
            result.map(|id| {
                project_with_started(
                    &state,
                    state
                        .entries
                        .get(&id)
                        .map(|entry| start_response(&entry.view(&id))),
                )
            })
        };
        self.resume_queued();
        self.settle_started(response?).await
    }

    async fn enqueue_with_placement(
        &self,
        request: InstallQueueRequest,
        setup: Option<SetupWork>,
        front: bool,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let item = self.resolve_target(&request).await?;
        let pin = match setup.as_ref() {
            Some(work) => work.instance().generation().clone(),
            None => self
                .inner
                .library
                .admit()
                .map_err(|_| InstallError::LibraryUnavailable)?,
        };
        let result = self.enqueue_resolved(request, item, pin, setup, front);
        self.resume_queued();
        result
    }

    fn enqueue_resolved(
        &self,
        request: InstallQueueRequest,
        item: InstallItem,
        pin: GenerationPin,
        setup: Option<SetupWork>,
        front: bool,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let mut state = self.inner.state.lock().expect("install queue lock");
        let result = self.admit_locked(&mut state, request, item, pin, setup, front);
        publish(&self.inner, &mut state);
        result.map(|id| {
            project_with_started(
                &state,
                state
                    .entries
                    .get(&id)
                    .map(|entry| start_response(&entry.view(&id))),
            )
        })
    }

    fn admit_locked(
        &self,
        state: &mut State,
        request: InstallQueueRequest,
        item: InstallItem,
        pin: GenerationPin,
        setup: Option<SetupWork>,
        front: bool,
    ) -> Result<String, InstallError> {
        let library_id = pin.library_id().to_string();
        if let InstallQueueRequest::Content { instance_id, .. } = &request {
            let (_, mutations) = self
                .content
                .as_ref()
                .ok_or(InstallError::ContentUnavailable)?;
            let record = mutations
                .directories()
                .registry()
                .get_live(
                    &instance_id
                        .parse()
                        .map_err(|_| InstallError::InvalidRequest)?,
                )
                .map_err(|_| InstallError::NotFound)?;
            if record.library_id != library_id {
                return Err(InstallError::LibraryUnavailable);
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let operation_id = OperationId::new();
        if state.closed || self.inner.owner.status().closing {
            return Err(InstallError::Closed);
        }
        if let Some(existing_id) = state
            .entries
            .iter()
            .find(|(_, entry)| !entry.status.phase.is_finished() && entry.request == request)
            .map(|(id, _)| id.clone())
        {
            let existing = state.entries.get(&existing_id).expect("existing install");
            if existing.item != item
                || !existing.pin.as_ref().is_some_and(|existing| {
                    existing.library_id() == pin.library_id()
                        && existing.generation() == pin.generation()
                })
            {
                return Err(InstallError::LibraryUnavailable);
            }
            if front && state.queued.iter().any(|id| id == &existing_id) {
                self.inner.storage.transaction(|db| {
                    db.execute("UPDATE install_queue SET accepted_at=(SELECT MIN(accepted_at)-1 FROM install_queue WHERE phase='queued') WHERE id=?1", [&existing_id])?;
                    Ok::<_, InstallError>(())
                })?;
                state.queued.retain(|id| id != &existing_id);
                state.queued.push_front(existing_id.clone());
            }
            let existing = state
                .entries
                .get_mut(&existing_id)
                .expect("existing install");
            if setup.is_some() {
                existing.setup = setup;
            }
            return Ok(existing_id);
        }
        if state.queued.len() + usize::from(state.active.is_some()) >= 128 {
            return Err(InstallError::AtCapacity);
        }
        let status = Status::queued(operation_id);
        let request_json = serde_json::to_string(&request).map_err(|_| InstallError::Storage)?;
        let item_json = serde_json::to_string(&item).map_err(|_| InstallError::Storage)?;
        let status_json = serde_json::to_string(&status.view(&id, &request))
            .map_err(|_| InstallError::Storage)?;
        self.inner.storage.transaction(|db| {
            let accepted_at = if front {
                db.query_row("SELECT COALESCE(MIN(accepted_at)-1,?1) FROM install_queue WHERE phase='queued'", [now_ms() as i64], |row| row.get::<_, i64>(0))?
            } else { now_ms() as i64 };
            db.execute("INSERT INTO install_queue(id,operation_id,library_id,request_json,target_json,status_json,phase,accepted_at) VALUES(?1,?2,?3,?4,?5,?6,'queued',?7)",
                params![id, status.operation_id.as_str(), library_id, request_json, item_json, status_json, accepted_at])?;
            Ok::<_, InstallError>(())
        })?;
        if front {
            state.queued.push_front(id.clone());
        } else {
            state.queued.push_back(id.clone());
        }
        let draft = state.draft.take().and_then(|draft| {
            let version = item
                .loader
                .as_ref()
                .map_or(&item.version_id, |loader| &loader.minecraft_version);
            if item.content.is_none() && *version == draft.version {
                draft.downloads.upgrade()
            } else {
                None
            }
        });
        state.entries.insert(
            id.clone(),
            Entry {
                draft,
                request,
                item,
                status,
                pin: Some(pin),
                started_at: None,
                cancel: CancellationToken::new(),
                setup,
            },
        );
        Ok(id)
    }

    pub async fn remove(&self, id: &str) -> Result<InstallQueueStateResponse, InstallError> {
        let setup = {
            let state = self.inner.state.lock().expect("install queue lock");
            if state.active.as_deref() == Some(id) {
                return Err(InstallError::Busy);
            }
            if !state.queued.iter().any(|queued| queued == id) {
                return Err(InstallError::NotFound);
            }
            state.entries.get(id).and_then(|entry| entry.setup.clone())
        };
        let Some(work) = setup else {
            return self.remove_queued(id);
        };
        let operation_id = uuid::Uuid::parse_str(id).map_err(|_| InstallError::InvalidRequest)?;
        let queue = self.clone();
        let id = id.to_owned();
        self.inner
            .owner
            .try_spawn(work.clone(), move |_| async move {
                queue.remove_queued(&id)?;
                let result = work.remove(operation_id).await;
                let mut state = queue.inner.state.lock().expect("install queue lock");
                state.registry_revision = state.registry_revision.saturating_add(1);
                publish(&queue.inner, &mut state);
                let mut response = project(&state);
                match result {
                    Ok(removed) => response.removed_instance_id = removed.map(|id| id.to_string()),
                    Err(_) => {
                        response.notice = Some(InstallQueueNoticeViewModel {
                            state_id: "removed_cleanup_pending".into(),
                            tone: Tone::Warn,
                            message: "Removed from queue. Instance cleanup is incomplete.".into(),
                            detail: Some("The instance may need deletion to be resumed.".into()),
                        })
                    }
                }
                Ok(response)
            })
            .map_err(|_| InstallError::Busy)?
            .join()
            .await
            .map_err(|_| InstallError::SettlementRequired)?
    }

    fn remove_queued(&self, id: &str) -> Result<InstallQueueStateResponse, InstallError> {
        let mut state = self.inner.state.lock().expect("install queue lock");
        if state.active.as_deref() == Some(id) {
            return Err(InstallError::Busy);
        }
        let position = state
            .queued
            .iter()
            .position(|queued| queued == id)
            .ok_or(InstallError::NotFound)?;
        let entry = state.entries.get_mut(id).ok_or(InstallError::NotFound)?;
        let mut status = entry.status.clone();
        status.finish(InstallOutcome::Removed, None, None);
        persist_status(&self.inner.storage, id, &entry.request, &status)?;
        entry.status = status;
        entry.pin = None;
        entry.setup = None;
        entry.draft = None;
        state.queued.remove(position);
        state.registry_revision = state.registry_revision.saturating_add(1);
        publish(&self.inner, &mut state);
        Ok(project(&state))
    }

    /// After a restart: settle the content change that was interrupted.
    pub async fn recover_interrupted(&self) -> Result<(), InstallError> {
        let id = self
            .inner
            .state
            .lock()
            .expect("install queue lock")
            .active
            .clone();
        match id {
            Some(id) => self.recover_content(&id).await,
            None => Ok(()),
        }
    }

    /// May be called after startup to resume only entries that never began effects.
    pub fn resume_queued(&self) {
        let mut changes = self.inner.owner.subscribe();
        self.start_next();
        let needs_scheduler = {
            let state = self.inner.state.lock().expect("install queue lock");
            !state.closed && state.active.is_none() && !state.queued.is_empty()
        };
        if !needs_scheduler || self.inner.scheduling.swap(true, Ordering::AcqRel) {
            return;
        }
        let queue = self.clone();
        let mut queue_changes = self.inner.latest.subscribe();
        let Ok(mut observers) = self.observers() else {
            self.inner.scheduling.store(false, Ordering::Release);
            return;
        };
        observers.tasks.spawn(async move {
            loop {
                {
                    let state = queue.inner.state.lock().expect("install queue lock");
                    if state.closed
                        || queue.inner.owner.status().closing
                        || state.active.is_some()
                        || state.queued.is_empty()
                    {
                        break;
                    }
                }
                tokio::select! {
                    change = changes.changed() => if change.is_err() { break; },
                    change = queue_changes.changed() => if change.is_err() { break; },
                }
                queue.start_next();
            }
            queue.inner.scheduling.store(false, Ordering::Release);
        });
    }

    /// Display metadata only. Selected installs still require `ready_version`
    /// to verify their exact files before reuse or launch.
    pub(crate) fn ready_version_ids(
        &self,
        pin: &GenerationPin,
    ) -> Result<BTreeSet<String>, InstallError> {
        const MAX_VERSION_IDS: usize = 4096;
        pin.revalidate()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        self.inner.storage.read(|db| {
            let mut statement = db.prepare(
                "SELECT version_id FROM installed_versions WHERE library_id=?1 ORDER BY version_id LIMIT ?2",
            )?;
            let mut rows = statement.query(params![pin.library_id().to_string(), MAX_VERSION_IDS + 1])?;
            let mut ids = BTreeSet::new();
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                if ids.len() == MAX_VERSION_IDS || axial_minecraft::portable_path::PortableFileName::new_exact(&id).is_err() {
                    return Err(InstallError::Storage);
                }
                ids.insert(id);
            }
            Ok(ids)
        })
    }

    pub async fn ready_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        self.inspect_version(
            pin,
            version_id,
            artifacts::Inspection::Reverified,
            false,
            None,
            None,
        )
        .await?
        .into_ready()
    }

    /// Other checks can hold every worker for a moment, and Play must not fail for that.
    pub(crate) async fn launch_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        let worker = self.work.admit(INSPECTION).await;
        self.inspect_version(
            pin,
            version_id,
            artifacts::Inspection::Reverified,
            false,
            None,
            Some(worker.map_err(|_| InstallError::AtCapacity)?),
        )
        .await?
        .into_ready()
    }

    pub(crate) fn release_idle_preparations(&self) {
        self.inner.inventories.release_idle();
    }

    /// Verified native directories this queue's library keeps for reuse.
    pub(crate) fn natives(&self) -> super::vanilla::NativeRetention {
        self.inner.natives.clone()
    }

    /// Settles native directories an earlier run left behind, unless a game
    /// from then still runs. Run once at startup, before launches are admitted;
    /// blocking I/O.
    pub fn recover_native_directories(&self) -> Result<usize, InstallError> {
        let pin = self
            .inner
            .library
            .admit()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let library = library_artifact(&pin.library_id().to_string());
        let Ok(_nobody_plays) = self
            .inner
            .exclusions
            .try_acquire(std::iter::empty::<String>(), [library])
        else {
            return Ok(0);
        };
        let operation = pin
            .managed_library()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        super::vanilla::recover_native_directories(&operation, &self.inner.natives)
            .map_err(|_| InstallError::SettlementRequired)
    }

    /// Settles every retained native directory no session uses. Called once
    /// launches have stopped (shutdown); blocking I/O.
    pub fn settle_retained_natives(&self) -> std::io::Result<()> {
        self.inner.natives.settle_idle()
    }

    pub(crate) async fn has_ready_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<bool, InstallError> {
        match self.ready_version(pin, version_id).await {
            Ok(_) => Ok(true),
            Err(InstallError::AtCapacity) => Err(InstallError::AtCapacity),
            Err(_) => Ok(false),
        }
    }

    pub(crate) async fn warm_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        base: &str,
    ) -> Option<(
        axial_minecraft::JavaVersion,
        Option<InstalledVersionReceipt>,
    )> {
        if let Some((java, inputs)) = self.inner.inventories.launch_hint(pin, version_id, base)
            && !inputs.is_some_and(|inputs| self.inner.natives.can_warm(&inputs))
        {
            return Some((java, None));
        }
        let budget = Arc::new(Mutex::new(artifacts::InventoryBudget::projection()));
        let installed = self
            .inspect_version(
                pin,
                version_id,
                artifacts::Inspection::Warm,
                false,
                Some(budget),
                None,
            )
            .await
            .ok()?
            .into_ready()
            .ok()?;
        Some((installed.version().java_for(base), Some(installed)))
    }

    pub(crate) async fn inspect_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        inspection: artifacts::Inspection,
        diagnostics: bool,
        budget: Option<Arc<Mutex<artifacts::InventoryBudget>>>,
        worker: Option<PhysicalWorkAdmission>,
    ) -> Result<VersionInspection, InstallError> {
        let library_id = pin.library_id().to_string();
        let version_id = version_id.to_owned();
        let storage = self.inner.storage.clone();
        let pin = pin.clone();
        let work = self.work.clone();
        let retention = inspection
            .reuses_hashes()
            .then(|| self.inner.inventories.clone());
        tokio::task::spawn_blocking(move || {
            let record = storage.read(|db| {
                let mut statement = db.prepare(
                    "SELECT length(CAST(inventory_json AS BLOB)), inventory_json
                     FROM installed_versions WHERE library_id=?1 AND version_id=?2",
                )?;
                let mut rows = statement.query(params![library_id, version_id])?;
                let Some(row) = rows.next()? else {
                    return Ok(None);
                };
                let bytes: u64 = row.get(0)?;
                if bytes > 128 << 20 {
                    return Err(InstallError::NotReady);
                }
                if let Some(budget) = &budget {
                    budget.lock().unwrap().reserve_record(bytes)?;
                }
                let scratch = work.try_reserve_scratch(bytes).map_err(|error| {
                    artifacts::inspection_capacity(&work, error, "inventory_record")
                })?;
                let record: String = row.get(1)?;
                Ok(Some((record, scratch)))
            })?;
            let (record, scratch) = record.ok_or(InstallError::NotReady)?;
            if record.len() > 128 << 20 {
                return Err(InstallError::NotReady);
            }
            let admission = match worker {
                Some(worker) => Ok(worker),
                None if inspection == artifacts::Inspection::Warm => work.try_admit_idle_read(),
                None => work.try_admit(INSPECTION),
            }
            .map_err(|error| artifacts::inspection_capacity(&work, error, "inventory_worker"))?;
            admission.run_inline(move |workers| {
                let retained = retention.map(|cache| (cache, inventory_digest(&record)));
                if let Some((cache, digest)) = &retained
                    && let Some(receipt) =
                        cache.reuse(&pin, &version_id, digest, budget.as_deref(), workers)?
                {
                    return Ok(VersionInspection::Ready(receipt));
                }
                let record_bytes = record.len() as u64;
                let activated = artifacts::DecodedVersion::decode(&record)?;
                drop(record);
                drop(scratch);
                let mut inspected = activated.inspect(
                    pin,
                    &version_id,
                    inspection,
                    diagnostics,
                    budget,
                    workers,
                )?;
                if let (Some((cache, digest)), VersionInspection::Ready(receipt)) =
                    (retained, &mut inspected)
                {
                    cache.insert(&digest, record_bytes, receipt);
                }
                Ok(inspected)
            })
        })
        .await
        .map_err(|_| InstallError::NotReady)?
    }

    fn start_next(&self) {
        let mut state = self.inner.state.lock().expect("install queue lock");
        if state.closed || state.active.is_some() || self.inner.owner.status().closing {
            return;
        }
        let Ok(mut observers) = self.observers() else {
            return;
        };
        let Some(id) = state.queued.front().cloned() else {
            return;
        };
        let entry = state.entries.get_mut(&id).expect("queued install exists");
        if let InstallQueueRequest::Content { instance_id, .. } = &entry.request {
            if self.content.is_none() {
                return;
            }
            let Ok(instance_id) = instance_id.parse::<InstanceId>() else {
                return;
            };
            if entry.setup.is_none()
                && crate::instances::setup::has_pending(&self.inner.storage, &instance_id)
                    .unwrap_or(true)
            {
                return;
            }
        }
        let Some(pin) = entry.pin.clone() else {
            return;
        };
        let Ok(lease) = self.inner.exclusions.try_acquire(
            std::iter::empty::<String>(),
            install_artifacts(&entry.request, &pin.library_id().to_string()),
        ) else {
            return;
        };
        let Ok(operation) = pin.managed_library() else {
            return;
        };
        let request = entry.request.clone();
        let cancel = entry.cancel.clone();
        let setup = entry.setup.clone();
        let mut starting = entry.status.clone();
        starting.phase = Phase::Starting;
        if persist_status(&self.inner.storage, &id, &request, &starting).is_err() {
            return;
        }
        entry.status = starting;
        entry.started_at = Some(now_ms());
        let draft = entry.draft.take();
        state.active = Some(id.clone());
        state.queued.pop_front();
        let queue = self.clone();
        let worker_id = id.clone();
        let retained = (pin.clone(), lease, operation.clone(), setup);
        let result = self
            .inner
            .owner
            .try_spawn(retained, move |owner_cancel| async move {
                let result = queue
                    .run(
                        &worker_id,
                        &pin,
                        &operation,
                        request,
                        draft,
                        cancel,
                        owner_cancel,
                    )
                    .await;
                queue.finish(&worker_id, result);
            });
        if let Ok(handle) = result {
            let queue = self.clone();
            // This waiter owns no effects. Every new worker is accepted by the
            // task owner only after the previous one has fully joined.
            observers.tasks.spawn(async move {
                queue.join_worker(&id, handle).await;
            });
        } else {
            let entry = state.entries.get_mut(&id).expect("install exists");
            entry.status.phase = Phase::Queued(Waiting::Slot);
            entry.started_at = None;
            let _ = persist_status(&self.inner.storage, &id, &entry.request, &entry.status);
            state.active = None;
            state.queued.push_front(id);
        }
        publish(&self.inner, &mut state);
    }

    async fn join_worker(&self, id: &str, handle: TaskHandle<()>) {
        if handle.join().await.is_err() {
            self.finish(id, self.interrupted(id));
        }
        if self.status(id).is_ok_and(|status| status.done) {
            self.invalidate_registry();
        }
        self.resume_queued();
    }

    /// What a worker that broke down leaves: a content change may be half done.
    fn interrupted(&self, id: &str) -> Result<InstallOutcome, WorkFailure> {
        let state = self.inner.state.lock().expect("install queue lock");
        match state.entries.get(id).map(|entry| &entry.request) {
            Some(InstallQueueRequest::Content { .. }) => Err(WorkFailure::Unsettled),
            _ => Err(WorkFailure::Failed(InstallError::Failed)),
        }
    }

    async fn run(
        &self,
        id: &str,
        pin: &GenerationPin,
        operation: &ManagedLibraryOperation,
        request: InstallQueueRequest,
        draft: Option<Arc<DownloadDraft>>,
        cancel: CancellationToken,
        owner_cancel: CancellationToken,
    ) -> Result<InstallOutcome, WorkFailure> {
        if cancel.is_cancelled() || owner_cancel.is_cancelled() {
            return Ok(InstallOutcome::Cancelled);
        }
        let phase = match request {
            InstallQueueRequest::Content { .. } => "content_planning",
            _ => "version_json",
        };
        self.progress(
            id,
            DownloadProgress {
                phase: phase.into(),
                current: 0,
                total: 1,
                file: None,
                error: None,
                done: false,
                bytes_done: None,
                bytes_total: None,
            },
        );
        self.check_space(pin)?;
        let runtime = self.inner.runtime.clone().with_draft(draft.as_ref());
        let queue = self.clone();
        let progress_id = id.to_owned();
        let progress = move |event| queue.progress(&progress_id, event);
        let cancelled = async {
            tokio::select! {
                _ = cancel.cancelled() => {},
                _ = owner_cancel.cancelled() => {},
            }
        };
        match request {
            InstallQueueRequest::Vanilla { version_id } => {
                #[cfg(feature = "test-support")]
                let installed = super::vanilla::install_with_test_endpoints(
                    operation,
                    runtime,
                    &version_id,
                    self.test_endpoints.clone(),
                    progress,
                    cancelled,
                )
                .await;
                #[cfg(not(feature = "test-support"))]
                let installed =
                    super::vanilla::install(operation, runtime, &version_id, progress, cancelled)
                        .await;
                let installed = installed.map_err(|error| {
                    log_download_failure(id, &error);
                    error.cause()
                })?;
                self.record_version(pin, installed).await?;
            }
            InstallQueueRequest::Loader {
                component_id,
                build_id,
            } => {
                let record = self
                    .resolve_loader_record(component_id, &build_id, cancelled)
                    .await?;
                #[cfg(feature = "test-support")]
                let installed = match self.test_endpoints.clone() {
                    Some(endpoints) => {
                        axial_minecraft::loaders::install_build_with_test_endpoints(
                            operation, runtime, record, endpoints, progress,
                        )
                        .await
                    }
                    None => {
                        axial_minecraft::loaders::install_build(
                            operation, runtime, record, progress,
                        )
                        .await
                    }
                };
                #[cfg(not(feature = "test-support"))]
                let installed =
                    axial_minecraft::loaders::install_build(operation, runtime, record, progress)
                        .await;
                let installed = installed.map_err(|error| {
                    log_loader_failure(id, &error);
                    error.cause()
                })?;
                self.record_version(pin, installed.base).await?;
                self.record_version(pin, installed.loader).await?;
            }
            InstallQueueRequest::Content {
                instance_id,
                action,
                ..
            } => {
                return self
                    .run_content(id, &instance_id, action, &owner_cancel)
                    .await;
            }
        }
        Ok(InstallOutcome::Succeeded)
    }

    async fn run_content(
        &self,
        id: &str,
        instance_id: &str,
        action: InstallQueueContentActionRequest,
        cancel: &CancellationToken,
    ) -> Result<InstallOutcome, WorkFailure> {
        let (service, mutations) = self
            .content
            .as_ref()
            .ok_or(WorkFailure::Failed(InstallError::ContentUnavailable))?;
        let instance_id: InstanceId = instance_id
            .parse()
            .map_err(|_| WorkFailure::Failed(InstallError::InvalidRequest))?;
        let (setup, version_id) = {
            let state = self.inner.state.lock().expect("install queue lock");
            let entry = state
                .entries
                .get(id)
                .ok_or(WorkFailure::Failed(InstallError::NotFound))?;
            (entry.setup.clone(), entry.item.version_id.clone())
        };
        let record = mutations
            .directories()
            .registry()
            .get_live(&instance_id)
            .map_err(|_| WorkFailure::Failed(InstallError::NotFound))?;
        if record.instance.version_id != version_id {
            return Err(WorkFailure::Failed(InstallError::ContentConflict));
        }
        let progress = self.content_progress(id);
        if let Some(work) = setup {
            self.ready_version(
                work.instance().generation(),
                &work.instance().record().instance.version_id,
            )
            .await
            .map_err(WorkFailure::Failed)?;
            return match work.execute(cancel, progress).await {
                Ok(()) => Ok(InstallOutcome::Succeeded),
                Err(crate::instances::model::InstanceError::Cancelled) => {
                    Ok(InstallOutcome::Cancelled)
                }
                Err(_)
                    if crate::content::install::has_pending(&self.inner.storage, &instance_id)
                        .unwrap_or(true) =>
                {
                    Err(WorkFailure::Unsettled)
                }
                Err(_) => Err(WorkFailure::Failed(InstallError::ContentConflict)),
            };
        }
        let mutations = mutations.as_ref().clone().with_progress(progress);
        let service = service.with_cancellation(cancel.clone());
        let result: Result<(), MutationError> = async {
            let task = match action {
                InstallQueueContentActionRequest::Install {
                    selections,
                    allow_incompatible,
                    replace_files,
                } => {
                    let admitted = mutations
                        .directories()
                        .admit(&instance_id)
                        .map_err(|_| MutationError::Unavailable)?;
                    if admitted.record().instance.version_id != version_id {
                        return Err(MutationError::Changed);
                    }
                    let plan = mutations
                        .plan_admitted(&service, &admitted, &selections)
                        .await?;
                    mutations.install_admitted(admitted, plan, allow_incompatible, replace_files)?
                }
                InstallQueueContentActionRequest::Uninstall { canonical_ids } => mutations
                    .remove_many(
                        &instance_id,
                        &canonical_ids
                            .into_iter()
                            .map(CanonicalId)
                            .collect::<Vec<_>>(),
                    )?,
                InstallQueueContentActionRequest::Modpack {
                    canonical_id,
                    version_id,
                    selected_file_ids,
                    include_overrides,
                } => {
                    let canonical_id = CanonicalId(canonical_id);
                    if selected_file_ids.is_empty() {
                        let pack = mutations
                            .resolve_pack(
                                &service,
                                &canonical_id,
                                crate::content::packs::PackVersion::Exact(&version_id),
                            )
                            .await?;
                        mutations.install_pack(&service, &instance_id, pack, include_overrides)?
                    } else {
                        mutations
                            .install_selected_pack(
                                &service,
                                &instance_id,
                                &canonical_id,
                                Some(&version_id),
                                &selected_file_ids,
                            )
                            .await?
                    }
                }
            };
            task.join().await.map_err(|_| MutationError::Pending)??;
            Ok(())
        }
        .await;
        self.content_outcome(&instance_id, result, cancel)
    }

    fn content_progress(&self, id: &str) -> Arc<dyn Fn(DownloadProgress) + Send + Sync> {
        let queue = self.clone();
        let id = id.to_owned();
        Arc::new(move |event| queue.progress(&id, event))
    }

    fn content_outcome(
        &self,
        instance_id: &InstanceId,
        result: Result<(), MutationError>,
        cancel: &CancellationToken,
    ) -> Result<InstallOutcome, WorkFailure> {
        match result {
            Ok(()) => Ok(InstallOutcome::Succeeded),
            Err(MutationError::Pending) => Err(WorkFailure::Unsettled),
            Err(_)
                if crate::content::install::has_pending(&self.inner.storage, instance_id)
                    .unwrap_or(true) =>
            {
                Err(WorkFailure::Unsettled)
            }
            Err(MutationError::Cancelled) => Ok(InstallOutcome::Cancelled),
            Err(_) if cancel.is_cancelled() => Ok(InstallOutcome::Cancelled),
            Err(MutationError::Incompatible(reasons)) => Err(WorkFailure::Explained(
                InstallError::ContentIncompatible,
                reasons.join(" "),
            )),
            Err(error) => Err(WorkFailure::Failed(content_failure(&error))),
        }
    }

    fn finish(&self, id: &str, result: Result<InstallOutcome, WorkFailure>) {
        let (outcome, error, detail) = match result {
            Ok(outcome) => (outcome, None, None),
            Err(WorkFailure::Failed(InstallError::Cancelled)) => {
                (InstallOutcome::Cancelled, None, None)
            }
            Err(WorkFailure::Failed(error)) => (InstallOutcome::Failed, Some(error), None),
            Err(WorkFailure::Explained(error, detail)) => {
                (InstallOutcome::Failed, Some(error), Some(detail))
            }
            Err(WorkFailure::Unsettled) => return self.require_settlement(id),
        };
        self.complete(id, outcome, error, detail);
    }

    /// Settles an interrupted content change from its journal, then ends its request.
    async fn recover_content(&self, id: &str) -> Result<(), InstallError> {
        let (_, mutations) = self
            .content
            .as_ref()
            .ok_or(InstallError::ContentUnavailable)?;
        let (pin, setup, instance_id, action) = {
            let state = self.inner.state.lock().expect("install queue lock");
            let entry = state.entries.get(id).ok_or(InstallError::NotFound)?;
            let InstallQueueRequest::Content {
                instance_id,
                action,
                ..
            } = entry.request.clone()
            else {
                return Err(InstallError::InvalidRequest);
            };
            let pin = entry.pin.clone().ok_or(InstallError::LibraryUnavailable)?;
            (pin, entry.setup.clone(), instance_id, action)
        };
        let instance: InstanceId = instance_id
            .parse()
            .map_err(|_| InstallError::InvalidRequest)?;
        if setup.is_none() && crate::instances::setup::has_pending(&self.inner.storage, &instance)?
        {
            return Err(InstallError::SettlementRequired);
        }
        {
            let mut state = self.inner.state.lock().expect("install queue lock");
            let entry = state.entries.get_mut(id).ok_or(InstallError::NotFound)?;
            if !entry.status.phase.is_settlement() {
                return Err(InstallError::Busy);
            }
            entry.status.phase = Phase::Starting;
            entry.status.bump();
            if entry.setup.is_some() {
                state.registry_revision = state.registry_revision.saturating_add(1);
            }
            publish(&self.inner, &mut state);
        }
        let mutations = mutations
            .as_ref()
            .clone()
            .with_progress(self.content_progress(id));
        let queue = self.clone();
        let worker_id = id.to_owned();
        let joined = self.observers().and_then(|mut observers| {
            let task = self
                .inner
                .owner
                .try_spawn((pin, setup.clone()), move |cancel| async move {
                    let pending =
                        crate::content::install::has_pending(&queue.inner.storage, &instance)
                            .unwrap_or(true);
                    let mut result = if pending {
                        let result = match mutations.resume(&instance) {
                            Ok(task) => task
                                .join()
                                .await
                                .map_err(|_| MutationError::Pending)
                                .and_then(|result| result)
                                .map(|_| ()),
                            Err(error) => Err(error),
                        };
                        queue.content_outcome(&instance, result, &cancel)
                    } else if setup.is_some() {
                        Ok(InstallOutcome::Succeeded)
                    } else {
                        Err(WorkFailure::Failed(InstallError::ContentInterrupted))
                    };
                    if setup.is_some() && matches!(result, Ok(InstallOutcome::Succeeded)) {
                        result = queue
                            .run_content(&worker_id, &instance_id, action, &cancel)
                            .await;
                    }
                    queue.finish(&worker_id, result);
                })
                .map_err(|_| InstallError::Closed)?;
            let queue = self.clone();
            let id = id.to_owned();
            let (sender, joined) = tokio::sync::oneshot::channel();
            observers.tasks.spawn(async move {
                queue.join_worker(&id, task).await;
                drop(queue);
                let _ = sender.send(());
            });
            Ok(joined)
        });
        match joined {
            Ok(joined) => {
                let _ = joined.await;
            }
            Err(error) => {
                self.require_settlement(id);
                return Err(error);
            }
        }
        if self.status(id)?.done {
            Ok(())
        } else {
            Err(InstallError::SettlementRequired)
        }
    }

    /// All files of this version are in place: check them once and record it as ready.
    async fn record_version(
        &self,
        pin: &GenerationPin,
        receipt: KnownGoodInstallReceipt,
    ) -> Result<(), InstallError> {
        let storage = self.inner.storage.clone();
        let inventories = self.inner.inventories.clone();
        let pin = pin.clone();
        let admission = self
            .work
            .admit(INSPECTION)
            .await
            .map_err(|_| InstallError::AtCapacity)?;
        admission
            .run_parallel(move |_, workers| {
                let version = ActivatedVersion::from_receipt(&receipt);
                let library_id = pin.library_id().to_string();
                let version_id = version.version_id.clone();
                let encoded =
                    serde_json::to_string(&version).map_err(|_| InstallError::Storage)?;
                let mut receipt = version.verify(pin, &workers)?;
                storage.transaction(|db| {
                    db.execute(
                        "INSERT OR REPLACE INTO installed_versions(library_id,version_id,inventory_json)
                         VALUES(?1,?2,?3)",
                        params![library_id, version_id, encoded],
                    )?;
                    Ok::<_, InstallError>(())
                })?;
                inventories.insert(
                    &inventory_digest(&encoded),
                    encoded.len() as u64,
                    &mut receipt,
                );
                Ok(())
            })
            .await
            .unwrap_or(Err(InstallError::Failed))
            .inspect_err(|error| {
                tracing::warn!(?error, "The installed version could not be recorded.");
            })
    }

    fn progress(&self, id: &str, mut event: DownloadProgress) {
        if event.done {
            return;
        }
        // Provider paths, filenames and errors are not public status text.
        event.file = None;
        event.error = None;
        let mut state = self.inner.state.lock().expect("install queue lock");
        let Some(entry) = state.entries.get_mut(id) else {
            return;
        };
        if matches!(
            entry.status.phase,
            Phase::Finished { .. } | Phase::SettlementRequired
        ) {
            return;
        }
        entry.status.phase = Phase::Running(event.clone());
        if let Some(previous) = entry
            .status
            .progress
            .iter_mut()
            .find(|previous| previous.phase == event.phase)
        {
            *previous = event;
        } else if entry.status.progress.len() < 32 {
            entry.status.progress.push(event);
        }
        entry.status.bump();
        publish(&self.inner, &mut state);
    }

    fn complete(
        &self,
        id: &str,
        outcome: InstallOutcome,
        error: Option<InstallError>,
        detail: Option<String>,
    ) {
        let mut state = self.inner.state.lock().expect("install queue lock");
        let Some(entry) = state.entries.get_mut(id) else {
            return;
        };
        if entry.status.phase.is_finished() {
            return;
        }
        entry.status.finish(outcome, error, detail.clone());
        if persist_status(&self.inner.storage, id, &entry.request, &entry.status).is_err() {
            // The next start finds the work unfinished and looks at it again.
            tracing::warn!("The end of an installation could not be stored.");
        }
        entry.pin = None;
        entry.setup = None;
        let item = entry.item.clone();
        let failure = error
            .map(|error| failure_view(error, detail))
            .map(|failure| {
                queue_failure(id, entry.status.operation_id.clone(), item.clone(), failure)
            });
        // A terminal result for an item supersedes its earlier failure.
        state
            .failures
            .retain(|previous| previous.install_item != item);
        if let Some(failure) = failure {
            state.failures.push_front(failure);
            state.failures.truncate(RETAINED_FAILURES);
        }
        state.active = None;
        state.registry_revision = state.registry_revision.saturating_add(1);
        publish(&self.inner, &mut state);
        drop(state);
        if outcome == InstallOutcome::Failed {
            if let Some(telemetry) = &self.telemetry {
                telemetry.emit(TelemetryEvent::ErrorCaptured {
                    kind: TelemetryErrorKind::InstallFailed,
                });
            }
        }
    }

    /// The content journal still has to finish or undo this change.
    fn require_settlement(&self, id: &str) {
        tracing::warn!("A content change still has to be settled.");
        let mut state = self.inner.state.lock().expect("install queue lock");
        let mut setup_changed = false;
        if let Some(entry) = state.entries.get_mut(id) {
            setup_changed = entry.setup.is_some() && !entry.status.phase.is_settlement();
            entry.status.phase = Phase::SettlementRequired;
            entry.status.bump();
            let _ = persist_status(&self.inner.storage, id, &entry.request, &entry.status);
        }
        if setup_changed {
            state.registry_revision = state.registry_revision.saturating_add(1);
        }
        publish(&self.inner, &mut state);
    }
}

fn preserved_content_instance(state: &State) -> Result<Option<InstanceId>, InstallError> {
    let Some(active) = state.active.as_ref() else {
        return Ok(None);
    };
    let entry = state
        .entries
        .get(active)
        .ok_or(InstallError::SettlementRequired)?;
    if !entry.status.phase.is_settlement() {
        return Err(InstallError::SettlementRequired);
    }
    match &entry.request {
        InstallQueueRequest::Content { instance_id, .. } => instance_id
            .parse()
            .map(Some)
            .map_err(|_| InstallError::InvalidRequest),
        _ => Err(InstallError::SettlementRequired),
    }
}

enum WorkFailure {
    Failed(InstallError),
    /// A refusal with a player-readable detail.
    Explained(InstallError, String),
    /// The content journal still has to finish or undo the change.
    Unsettled,
}

fn observer_finished(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        tracing::warn!(
            panicked = error.is_panic(),
            cancelled = error.is_cancelled(),
            "Install queue observer did not finish normally."
        );
    }
}

fn log_loader_failure(install_id: &str, error: &LoaderError) {
    if let LoaderError::BaseInstallFailed { error, .. } = error {
        return log_download_failure(install_id, error);
    }
    let (io_kind, raw_os_error) = match error {
        LoaderError::Io(error) => (Some(error.kind()), error.raw_os_error()),
        _ => (None, None),
    };
    let facts = match error {
        LoaderError::ArtifactDownloadFailed { facts } => facts.as_slice(),
        _ => &[],
    };
    let recent_facts: Vec<_> = facts
        .iter()
        .rev()
        .take(8)
        .map(|fact| {
            let status = fact.fields.iter().find(|(key, _)| key == "status");
            (
                fact.kind,
                fact.target.as_str(),
                status.map(|(_, value)| value),
            )
        })
        .collect();
    tracing::warn!(
        install_id,
        category = error.category(),
        ?recent_facts,
        provider_kind = ?error.provider_failure_kind(),
        http_status = error.provider_status(),
        ?io_kind,
        raw_os_error,
        "Loader installer failed."
    );
}

fn log_download_failure(install_id: &str, error: &DownloadError) {
    let category = match error {
        DownloadError::FileOperation(_) => "file_operation",
        DownloadError::ResolveManifest(_) => "resolve_manifest",
        DownloadError::Request(_) => "request",
        DownloadError::ParseVersion(_) => "parse_version",
        DownloadError::PrepareRuntime(_) => "prepare_runtime",
        DownloadError::RuntimeSource(_) => "runtime_source",
        DownloadError::RuntimeUnavailableForPlatform { .. } => "runtime_unavailable",
        DownloadError::Integrity(_) => "integrity",
        DownloadError::LibraryPlan(_) => "library_plan",
        DownloadError::Cancelled => "cancelled",
    };
    let (file, request, runtime) = match error {
        DownloadError::FileOperation(error) => (Some(error), None, None),
        DownloadError::Request(error) => (None, Some(error), None),
        DownloadError::RuntimeSource(error) => (None, None, Some(error.kind().as_str())),
        _ => (None, None, None),
    };
    tracing::warn!(
        install_id,
        category,
        file_failure_class = ?error.file_failure_class(),
        io_kind = ?file.map(std::io::Error::kind),
        raw_os_error = file.and_then(std::io::Error::raw_os_error),
        http_status = request.and_then(|error| error.status()).map(|status| status.as_u16()),
        is_timeout = request.map(|error| error.is_timeout()),
        is_connect = request.map(|error| error.is_connect()),
        is_decode = request.map(|error| error.is_decode()),
        runtime_source_kind = runtime,
        "Minecraft installer failed."
    );
}

impl From<InstallError> for WorkFailure {
    fn from(error: InstallError) -> Self {
        Self::Failed(error)
    }
}

fn inventory_digest(record: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(record.as_bytes()).into()
}

fn item_for_loader(record: &LoaderBuildRecord) -> InstallItem {
    InstallItem {
        version_id: record.version_id.clone(),
        content: None,
        loader: Some(InstallLoaderItem {
            component_id: record.component_id,
            build_id: record.build_id.clone(),
            minecraft_version: record.minecraft_version.clone(),
            loader_version: record.loader_version.clone(),
        }),
    }
}
pub fn library_artifact(library_id: &str) -> ArtifactKey {
    ArtifactKey::new(library_id, "managed-game-artifacts")
}
fn install_artifacts(request: &InstallQueueRequest, library_id: &str) -> Vec<ArtifactKey> {
    match request {
        InstallQueueRequest::Content { .. } => Vec::new(),
        _ => vec![library_artifact(library_id)],
    }
}
fn validate_content_request(
    label: &str,
    action: &InstallQueueContentActionRequest,
) -> Result<(), InstallError> {
    fn text(value: &str, maximum: usize) -> bool {
        !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
    }
    fn canonical(value: &str) -> bool {
        value.strip_prefix("modrinth:").is_some_and(|id| {
            text(id, 256)
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
    }
    /// A file-imported pack is named by its archive's SHA-512.
    fn pack(value: &str) -> bool {
        canonical(value)
            || value.strip_prefix("local:").is_some_and(|hash| {
                hash.len() == 128
                    && hash
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
    }
    if !text(label, 256) {
        return Err(InstallError::InvalidRequest);
    }
    let valid = match action {
        InstallQueueContentActionRequest::Install {
            selections,
            replace_files,
            ..
        } => {
            !selections.is_empty()
                && selections.len() <= 256
                && replace_files.len() <= 256
                && replace_files.iter().all(|path| text(path, 512))
                && selections.iter().all(|selection| {
                    selection.kind != ContentKind::Modpack
                        && canonical(&selection.canonical_id)
                        && selection.version_id.as_ref().is_none_or(|id| text(id, 256))
                })
                && selections
                    .iter()
                    .map(|selection| &selection.canonical_id)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == selections.len()
        }
        InstallQueueContentActionRequest::Uninstall { canonical_ids } => {
            !canonical_ids.is_empty()
                && canonical_ids.len() <= 256
                && canonical_ids.iter().all(|id| pack(id))
                && canonical_ids
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == canonical_ids.len()
        }
        InstallQueueContentActionRequest::Modpack {
            canonical_id,
            version_id,
            selected_file_ids,
            include_overrides,
        } => {
            pack(canonical_id)
                && text(version_id, 256)
                && selected_file_ids.len() <= 500
                && selected_file_ids.iter().all(|id| text(id, 2048))
                && selected_file_ids
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == selected_file_ids.len()
                && (selected_file_ids.is_empty() || !include_overrides)
        }
    };
    if valid {
        Ok(())
    } else {
        Err(InstallError::InvalidRequest)
    }
}
fn item_label(item: &InstallItem) -> String {
    if let Some(content) = &item.content {
        return content.label.clone();
    }
    if let Some(loader) = &item.loader {
        let name = loader.component_id.display_name();
        let version = loader.loader_version.trim();
        let label = if version.is_empty() {
            format!("{name} loader")
        } else {
            format!("{name} {version}")
        };
        let minecraft = loader.minecraft_version.trim();
        return if minecraft.is_empty() {
            label
        } else {
            format!("{label} for Minecraft {minecraft}")
        };
    }
    let version = item.version_id.trim();
    if version.is_empty() {
        "Minecraft".into()
    } else {
        format!("Minecraft {version}")
    }
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
fn persist_status(
    storage: &MetadataStore,
    id: &str,
    request: &InstallQueueRequest,
    status: &Status,
) -> Result<(), InstallError> {
    let encoded =
        serde_json::to_string(&status.view(id, request)).map_err(|_| InstallError::Storage)?;
    storage.transaction(|db| {
        let changed = db.execute(
            "UPDATE install_queue SET status_json=?1, phase=?2 WHERE id=?3",
            params![encoded, status.phase.column(), id],
        )?;
        if changed != 1 {
            return Err(InstallError::Storage);
        }
        Ok(())
    })
}
fn start_response(status: &InstallStatusResponse) -> InstallStartResponse {
    InstallStartResponse {
        install_id: status.install_id.clone(),
        operation_id: status.operation_id.clone(),
        view_model: status.view_model.clone(),
    }
}
/// Classify by the content owner's refusal so local failures never claim the
/// network was at fault.
fn content_failure(error: &MutationError) -> InstallError {
    use crate::content::{catalog::ContentError, packs::PackError};
    match error {
        MutationError::Changed
        | MutationError::Conflict
        | MutationError::NotFound
        | MutationError::Managed
        | MutationError::Duplicate(_)
        | MutationError::Pack(PackError::SelectionChanged | PackError::Conflict(_)) => {
            InstallError::ContentConflict
        }
        MutationError::Required => InstallError::ContentRequired,
        MutationError::Incompatible(_) => InstallError::ContentIncompatible,
        MutationError::Integrity | MutationError::Pack(PackError::Integrity) => {
            InstallError::ContentIntegrity
        }
        MutationError::Capacity | MutationError::Pack(PackError::TooLarge) => {
            InstallError::ContentTooLarge
        }
        MutationError::Files | MutationError::StreamingUnsupported | MutationError::Storage(_) => {
            InstallError::ContentFiles
        }
        MutationError::Content(
            ContentError::Parse(_) | ContentError::ProviderMetadataInvalid(_),
        )
        | MutationError::Pack(
            PackError::Invalid(_) | PackError::Unsupported | PackError::DisallowedHost,
        ) => InstallError::ContentInvalid,
        MutationError::Pack(PackError::NoMatchingVersion)
        | MutationError::Content(ContentError::Unavailable | ContentError::Invalid(_)) => {
            InstallError::ContentUnavailable
        }
        MutationError::StorageFull => InstallError::StorageFull,
        MutationError::Pending => InstallError::SettlementRequired,
        MutationError::Cancelled | MutationError::Pack(PackError::Cancelled) => {
            InstallError::Cancelled
        }
        MutationError::Unavailable
        | MutationError::Content(ContentError::Provider(_))
        | MutationError::Pack(PackError::Download | PackError::Provider) => InstallError::Failed,
    }
}

fn failure_view(error: InstallError, detail: Option<String>) -> InstallFailureViewModel {
    let disabled_reason = match error {
        InstallError::ContentRequired | InstallError::ContentIncompatible => {
            Some("Change the instance's content first.".into())
        }
        InstallError::RuntimeUnavailable => {
            Some("Choose a version supported on this computer.".into())
        }
        _ => None,
    };
    InstallFailureViewModel {
        state_id: "failed".into(),
        title: "Installation failed".into(),
        tone: Tone::Err,
        summary: error.to_string(),
        detail,
        details: Vec::new(),
        retry_action: InstallActionViewModel {
            enabled: disabled_reason.is_none(),
            disabled_reason,
            ..InstallActionViewModel::enabled("retry", "Retry")
        },
        dismiss_action: InstallActionViewModel::enabled("dismiss", "Dismiss"),
    }
}
fn queue_failure(
    id: &str,
    operation_id: OperationId,
    item: InstallItem,
    failure: InstallFailureViewModel,
) -> InstallQueueFailureViewModel {
    InstallQueueFailureViewModel {
        failed_at_ms: now_ms(),
        queue_id: id.into(),
        install_id: id.into(),
        operation_id,
        label: item_label(&item),
        install_item: item,
        failure_view_model: failure,
    }
}
fn publish(inner: &Inner, state: &mut State) {
    state.revision = state.revision.saturating_add(1);
    inner.latest.send_replace(project(state));
}
fn project_with_started(
    state: &State,
    started_install: Option<InstallStartResponse>,
) -> InstallQueueStateResponse {
    let mut snapshot = project(state);
    snapshot.started_install = started_install;
    snapshot
}
fn project(state: &State) -> InstallQueueStateResponse {
    let active = state.active.as_ref().and_then(|id| {
        let entry = state.entries.get(id)?;
        let progress = entry.status.phase.view();
        Some(InstallQueueActiveViewModel {
            queue_id: id.clone(),
            install_id: Some(id.clone()),
            operation_id: Some(entry.status.operation_id.clone()),
            install_started_at_ms: entry.started_at,
            kind: (&entry.request).into(),
            title: item_label(&entry.item),
            label: item_label(&entry.item),
            summary: progress.label.clone(),
            install_item: entry.item.clone(),
            progress,
        })
    });
    let total = state.queued.len();
    let items: Vec<_> = state
        .queued
        .iter()
        .enumerate()
        .filter_map(|(index, id)| {
            state
                .entries
                .get(id)
                .map(|entry| InstallQueuedItemViewModel {
                    queue_id: id.clone(),
                    state_id: "queued".into(),
                    kind: (&entry.request).into(),
                    title: item_label(&entry.item),
                    label: item_label(&entry.item),
                    summary: "Waiting to install".into(),
                    detail: String::new(),
                    position: index + 1,
                    total,
                    install_item: entry.item.clone(),
                    remove_action: InstallActionViewModel::enabled(
                        "remove_from_queue",
                        "Remove from queue",
                    ),
                })
        })
        .collect();
    let (state_id, status_label) = match (active.is_some(), total) {
        (true, _) => ("active", "Installing"),
        (_, 0) => ("empty", "Install queue"),
        _ => ("queued", "Install queue"),
    };
    // Keep the failure if a queued retry is removed, but never offer both actions at once.
    let failures = state
        .failures
        .iter()
        .filter(|f| {
            active.iter().all(|a| a.install_item != f.install_item)
                && !items.iter().any(|q| q.install_item == f.install_item)
        })
        .cloned()
        .collect();
    InstallQueueStateResponse {
        queue_epoch: state.epoch.clone(),
        revision: state.revision,
        registry_revision: state.registry_revision,
        failures,
        active,
        items,
        view_model: InstallQueueViewModel {
            state_id: state_id.into(),
            status_label: status_label.into(),
            title: "Install queue".into(),
            summary: String::new(),
            queued_count: total,
            queued_count_label: format!("{total} queued"),
            queued_item_label: "Queued installs".into(),
            next_label: None,
            active_queued_count_label: None,
            section_title: "Up next".into(),
            empty_title: "No queued installs".into(),
            empty_summary: "Installations will appear here.".into(),
        },
        notice: None,
        started_install: None,
        removed_instance_id: None,
    }
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn loader_failures_keep_their_safe_cause_in_the_serialized_view() {
        let private = "private path /profile?token=secret";
        for (failure, summary) in [
            (
                axial_minecraft::LoaderError::ProcessorFailed(private.into()),
                "Loader preparation failed before installation could finish.",
            ),
            (
                axial_minecraft::LoaderError::ArtifactMissing(private.into()),
                "The selected loader build is unavailable.",
            ),
        ] {
            let view = serde_json::to_value(failure_view(failure.cause(), None)).unwrap();
            assert_eq!(view["summary"], summary);
            assert_eq!(view["state_id"], "failed");
            assert!(!view.to_string().contains("private"));
            assert!(!view.to_string().contains("secret"));
        }
    }

    #[test]
    fn settled_failures_keep_the_safe_platform_cause_and_truthful_retry() {
        for (error, expected, retry) in [
            (
                DownloadError::RuntimeUnavailableForPlatform {
                    component: "jre-legacy".into(),
                    platform: "linux-i386".into(),
                },
                InstallError::RuntimeUnavailable,
                false,
            ),
            (
                DownloadError::FileOperation(std::io::Error::from(std::io::ErrorKind::StorageFull)),
                InstallError::StorageFull,
                true,
            ),
            (
                DownloadError::FileOperation(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "/private/path is unsettled",
                )),
                InstallError::Files,
                true,
            ),
            (
                DownloadError::Integrity("sha1 mismatch at /private/path".into()),
                InstallError::Failed,
                true,
            ),
        ] {
            let cause = error.cause();
            assert_eq!(cause, expected);
            let view = serde_json::to_value(failure_view(cause, None)).unwrap();
            let summary = view["summary"].as_str().unwrap();
            assert_eq!(summary, expected.to_string());
            assert!(!summary.contains("/private"), "{summary}");
            assert_eq!(view["retry_action"]["enabled"], retry, "{summary}");
        }
    }
    use crate::library::LibraryOpenOutcome;

    #[test]
    fn local_pack_ids_are_admitted_only_as_exact_archive_hashes_for_pack_actions() {
        let local = format!("local:{}", "ab".repeat(64));
        let modpack = |id: &str| InstallQueueContentActionRequest::Modpack {
            canonical_id: id.into(),
            version_id: "ab".repeat(64),
            selected_file_ids: Vec::new(),
            include_overrides: true,
        };
        validate_content_request("Setting up pack", &modpack(&local)).unwrap();
        validate_content_request(
            "Remove pack",
            &InstallQueueContentActionRequest::Uninstall {
                canonical_ids: vec![local.clone()],
            },
        )
        .unwrap();
        for id in [
            format!("local:{}", "AB".repeat(64)),
            format!("local:{}", "ab".repeat(63)),
            "local:../x".into(),
            "other:abc".into(),
        ] {
            assert!(
                validate_content_request("Pack", &modpack(&id)).is_err(),
                "{id}"
            );
        }
        assert!(
            validate_content_request(
                "Install",
                &InstallQueueContentActionRequest::Install {
                    selections: vec![crate::content::resolve::ResolutionSelection {
                        canonical_id: local,
                        version_id: None,
                        kind: ContentKind::Mod,
                    }],
                    allow_incompatible: false,
                    replace_files: Vec::new(),
                },
            )
            .is_err()
        );
    }

    #[test]
    fn content_refusals_keep_their_cause_and_block_futile_retries() {
        use crate::content::{catalog::ContentError, packs::PackError};
        for (error, expected) in [
            (MutationError::Required, InstallError::ContentRequired),
            (MutationError::Changed, InstallError::ContentConflict),
            (MutationError::Files, InstallError::ContentFiles),
            (MutationError::StorageFull, InstallError::StorageFull),
            (MutationError::Integrity, InstallError::ContentIntegrity),
            (MutationError::Capacity, InstallError::ContentTooLarge),
            (
                MutationError::Pack(PackError::Invalid("index")),
                InstallError::ContentInvalid,
            ),
            (
                MutationError::Content(ContentError::Provider(
                    crate::network::DownloadError::Network,
                )),
                InstallError::Failed,
            ),
            (MutationError::Unavailable, InstallError::Failed),
        ] {
            assert_eq!(content_failure(&error), expected, "{error:?}");
        }
        let detail = "Sodium Extra needs Fabric Loader 0.20.1 or newer. This instance has 0.19.3.";
        let failure = failure_view(InstallError::ContentIncompatible, Some(detail.into()));
        assert_eq!(failure.detail.as_deref(), Some(detail));
        assert!(!failure.retry_action.enabled);
        assert!(!failure.summary.contains("connection"));
    }

    fn open_queue(
        storage: Arc<MetadataStore>,
        library: LibraryLifecycle,
        exclusions: Exclusions,
        owner: TaskOwner,
        runtime: ManagedRuntimeCache,
    ) -> Result<InstallQueue, InstallError> {
        InstallQueue::new(storage, library, exclusions, owner, runtime)
            .map(|queue| queue.with_physical_work(artifacts::tests::fixture_physical_work()))
    }

    pub(crate) fn fixture() -> (
        tempfile::TempDir,
        Arc<MetadataStore>,
        LibraryLifecycle,
        Exclusions,
        TaskOwner,
        InstallQueue,
    ) {
        let root =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let library = match LibraryLifecycle::open(root.path()) {
            LibraryOpenOutcome::Ready(library) => library,
            _ => panic!("isolated library admission"),
        };
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        let exclusions = Exclusions::new();
        let owner = TaskOwner::new(4).unwrap();
        let runtime = ManagedRuntimeCache::isolated_for_test().unwrap();
        let queue = open_queue(
            storage.clone(),
            library.clone(),
            exclusions.clone(),
            owner.clone(),
            runtime,
        )
        .unwrap();
        (root, storage, library, exclusions, owner, queue)
    }

    fn tree_contents(root: &std::path::Path) -> BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
        use std::io::Read;
        const FILE_BYTES: u64 = 4 * 1024 * 1024;
        const TOTAL_BYTES: u64 = 8 * 1024 * 1024;
        let mut files = BTreeMap::new();
        let mut pending = vec![root.to_owned()];
        let mut total_bytes = 0;
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if cfg!(windows) && path == root.join(axial_fs::ROOT_LEASE_NAME) {
                    continue;
                }
                assert!(files.len() < 128, "fixture tree exceeded its bound");
                let metadata = std::fs::symlink_metadata(&path).unwrap();
                let bytes = if metadata.is_dir() {
                    pending.push(path.clone());
                    None
                } else {
                    assert!(metadata.is_file() && metadata.len() <= FILE_BYTES);
                    assert!(total_bytes + metadata.len() <= TOTAL_BYTES);
                    let file = std::fs::File::open(&path).unwrap();
                    assert!(file.metadata().unwrap().is_file());
                    let mut bytes = Vec::new();
                    file.take(FILE_BYTES.min(TOTAL_BYTES - total_bytes) + 1)
                        .read_to_end(&mut bytes)
                        .unwrap();
                    assert_eq!(bytes.len() as u64, metadata.len());
                    total_bytes += bytes.len() as u64;
                    assert!(bytes.len() as u64 <= FILE_BYTES && total_bytes <= TOTAL_BYTES);
                    Some(bytes)
                };
                files.insert(path.strip_prefix(root).unwrap().to_owned(), bytes);
            }
        }
        files
    }

    #[tokio::test]
    async fn shutdown_cancels_accepted_loader_while_worker_provider_body_is_pending() {
        use futures_util::FutureExt;
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (root, storage, library, exclusions, owner, isolated_queue) = fixture();
        drop(isolated_queue);
        let runtime = library.runtime_cache().unwrap();
        let pin = library.admit().unwrap();
        let library_id = pin.library_id().to_string();
        let operation = pin.managed_library().unwrap();
        operation.prepare_layout().unwrap();
        drop(operation);
        drop(pin);
        std::fs::write(
            root.path().join("unrelated-user-file.txt"),
            b"preserve these bytes\n",
        )
        .unwrap();
        let before = tree_contents(root.path());
        let generation = library.snapshot().current.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/v2/versions/loader/1.21.4",
            listener.local_addr().unwrap()
        )
        .parse()
        .unwrap();
        let queue = open_queue(
            storage.clone(),
            library.clone(),
            exclusions.clone(),
            owner.clone(),
            runtime.clone(),
        )
        .unwrap()
        .with_loader_url(url);
        let (requested, observed) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(async move {
            let mut requested = Some(requested);
            let mut released = Some(released);
            for index in 0..2 {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .expect("loader provider request was not received")
                        .unwrap();
                let mut request = [0_u8; 4096];
                let mut length = 0;
                tokio::time::timeout(Duration::from_secs(2), async {
                    while !request[..length]
                        .windows(4)
                        .any(|bytes| bytes == b"\r\n\r\n")
                    {
                        assert!(
                            length < request.len(),
                            "provider request headers exceeded bound"
                        );
                        let read = socket.read(&mut request[length..]).await.unwrap();
                        assert!(read > 0, "provider request closed before its headers");
                        length += read;
                    }
                })
                .await
                .expect("provider request headers timed out");
                assert!(
                    request[..length].starts_with(b"GET /v2/versions/loader/1.21.4 HTTP/1.1\r\n")
                );
                let body: &[u8] = if index == 0 {
                    br#"[{"loader":{"version":"0.16.14","stable":true,"maven":"net.fabricmc:fabric-loader:0.16.14"},"intermediary":{"version":"1.21.4","maven":"net.fabricmc:intermediary:1.21.4"},"launcherMeta":{"mainClass":{"client":"net.fabricmc.loader.impl.launch.knot.KnotClient"}}}]"#
                } else {
                    // Releasing the baseline worker must refuse before materialization.
                    b"[]"
                };
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                tokio::time::timeout(Duration::from_secs(2), socket.write_all(headers.as_bytes()))
                    .await
                    .unwrap()
                    .unwrap();
                if index == 1 {
                    requested.take().unwrap().send(()).unwrap();
                    tokio::time::timeout(Duration::from_secs(8), released.take().unwrap())
                        .await
                        .expect("worker provider body was not released")
                        .unwrap();
                }
                match tokio::time::timeout(Duration::from_secs(2), socket.write_all(body))
                    .await
                    .unwrap()
                {
                    Ok(()) => {}
                    Err(error)
                        if index == 1
                            && matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe
                                    | std::io::ErrorKind::ConnectionReset
                            ) => {}
                    Err(error) => panic!("provider response failed: {error}"),
                }
            }
        });
        let build_id =
            axial_minecraft::loaders::build_id_for(LoaderComponentId::Fabric, "1.21.4", "0.16.14");
        let mut caller = Some(tokio::spawn({
            let queue = queue.clone();
            let build_id = build_id.clone();
            async move {
                queue
                    .enqueue(InstallQueueRequest::Loader {
                        component_id: LoaderComponentId::Fabric,
                        build_id,
                    })
                    .await
            }
        }));
        let mut started = None;
        let journey = std::panic::AssertUnwindSafe(async {
            let joined = tokio::time::timeout(Duration::from_secs(5), caller.as_mut().unwrap())
                .await
                .expect("queue admission did not return");
            drop(caller.take());
            let response = joined.unwrap().unwrap();
            started = response.started_install;
            let started = started
                .as_ref()
                .expect("queue admission omitted install identity")
                .clone();
            tokio::time::timeout(Duration::from_secs(5), observed)
                .await
                .expect("worker provider request was not observed")
                .unwrap();
            let status = queue.status(&started.install_id).unwrap();
            let active = queue
                .snapshot()
                .active
                .expect("accepted worker was not active");
            let accepted = owner.status();
            let pinned = library.snapshot().current.unwrap();
            let excluded = matches!(
                exclusions.try_acquire(
                    std::iter::empty::<String>(),
                    [library_artifact(&library_id)]
                ),
                Err(crate::tasks::ExclusionError::Busy)
            );
            let held = !server.is_finished();
            let unchanged_while_held = tree_contents(root.path()) == before;
            queue.close_admission();
            let held_shutdown = owner.shutdown(Duration::from_secs(2)).await;
            let receipted = owner
                .shutdown_receipt()
                .is_some_and(|receipt| receipt.belongs_to(&owner));
            let after_shutdown = queue.status(&started.install_id).unwrap();
            let body_still_held = !server.is_finished();
            move || {
                assert!(!status.done && status.outcome.is_none());
                assert_eq!(status.install_id, started.install_id);
                assert_eq!(status.operation_id, started.operation_id);
                assert_eq!(status.view_model.phase_id, "version_json");
                assert_eq!(active.queue_id, started.install_id);
                assert_eq!(active.install_item.loader.unwrap().build_id, build_id);
                assert!(accepted.unsettled.is_empty() && accepted.running.len() == 1);
                assert_eq!(pinned.generation, generation.generation);
                assert_eq!(pinned.library_id, generation.library_id);
                assert!(pinned.pins > generation.pins && excluded && held && body_still_held);
                assert!(unchanged_while_held);
                (held_shutdown, receipted, after_shutdown)
            }
        })
        .catch_unwind()
        .await;

        queue.close_admission();
        let released = release.send(());
        let shutdown = std::panic::AssertUnwindSafe(owner.shutdown(Duration::from_secs(15)))
            .catch_unwind()
            .await;
        let caller_joined = match caller.take() {
            Some(mut caller) => {
                match tokio::time::timeout(Duration::from_secs(5), &mut caller).await {
                    Ok(joined) => joined.is_ok(),
                    Err(_) => {
                        caller.abort();
                        let _ = tokio::time::timeout(Duration::from_secs(1), caller).await;
                        false
                    }
                }
            }
            None => true,
        };
        let observers = tokio::time::timeout(Duration::from_secs(5), queue.join_observers()).await;
        let server_joined = match tokio::time::timeout(Duration::from_secs(18), &mut server).await {
            Ok(joined) => joined.is_ok(),
            Err(_) => {
                server.abort();
                let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
                false
            }
        };
        let final_state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let status = started
                .as_ref()
                .map(|started| queue.status(&started.install_id).unwrap());
            let reopened = open_queue(
                storage,
                library.clone(),
                exclusions.clone(),
                owner.clone(),
                runtime.clone(),
            )
            .unwrap();
            let persisted = started
                .as_ref()
                .map(|started| reopened.status(&started.install_id).unwrap());
            (
                status,
                persisted,
                queue.snapshot(),
                tree_contents(root.path()),
            )
        }));
        let receipt = owner.shutdown_receipt();
        let receipted = receipt
            .as_ref()
            .is_some_and(|receipt| receipt.belongs_to(&owner));
        let queue_preserved = receipt
            .as_ref()
            .map(|receipt| queue.preserve_shutdown(receipt));
        let idle = owner.status().is_idle();
        let unsettled = queue.has_unsettled_effects();
        let exclusion_released = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&library_id)],
            )
            .is_ok();
        let runtime_settled = runtime.settle();
        drop(receipt);
        drop(queue);
        drop(runtime);
        drop(owner);
        let pins = library.wait_for_pins(Duration::from_secs(2)).await;
        let preserved = if matches!(&shutdown, Ok(Ok(())))
            && matches!(&observers, Ok(Ok(())))
            && server_joined
            && caller_joined
            && receipted
            && idle
            && !unsettled
            && matches!(&queue_preserved, Some(Ok(())))
            && runtime_settled.is_ok()
            && pins.is_ok()
        {
            Some(library.try_preserve())
        } else {
            None
        };
        let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(
                released.is_ok(),
                "worker provider gate ended before cleanup"
            );
            assert!(
                matches!(shutdown, Ok(Ok(()))),
                "worker did not join after provider refusal release: {shutdown:?}"
            );
            assert!(caller_joined && server_joined && matches!(observers, Ok(Ok(()))));
            assert!(receipted && idle && !unsettled && exclusion_released);
            assert!(matches!(queue_preserved, Some(Ok(()))) && runtime_settled.is_ok());
            assert!(pins.is_ok() && matches!(preserved, Some(Ok(()))));
            let (status, persisted, snapshot, after) = final_state.unwrap();
            let status = status.expect("queue admission was not observed");
            assert!(status.done && snapshot.active.is_none() && snapshot.items.is_empty());
            assert_eq!(persisted.as_ref(), Some(&status));
            assert_eq!(after, before);
            let (held_shutdown, held_receipted, held_status) = match journey {
                Ok(verify) => verify(),
                Err(panic) => std::panic::resume_unwind(panic),
            };
            assert!(
                held_shutdown.is_ok() && held_receipted,
                "accepted loader worker did not settle while provider body was withheld: {held_shutdown:?}"
            );
            assert!(held_status.done);
            assert_eq!(held_status.outcome, Some(InstallOutcome::Cancelled));
            assert_eq!(status, held_status);
        }));
        if let Err(panic) = verification {
            eprintln!("Retained loader worker fixture: {}", root.keep().display());
            std::panic::resume_unwind(panic);
        }
    }

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn shutdown_cancels_vanilla_while_version_metadata_body_is_pending() {
        use futures_util::FutureExt;
        use sha1::{Digest, Sha1};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const VERSION: &str = "1.21.4";

        let (root, storage, library, exclusions, owner, isolated_queue) = fixture();
        drop(isolated_queue);
        let preparation = std::panic::AssertUnwindSafe(async {
            let runtime = library.runtime_cache().unwrap();
            let pin = library.admit().unwrap();
            let library_id = pin.library_id().to_string();
            let operation = pin.managed_library().unwrap();
            operation.prepare_layout().unwrap();
            drop(operation);
            drop(pin);
            std::fs::write(
                root.path().join("unrelated-user-file.txt"),
                b"preserve these bytes\n",
            )
            .unwrap();
            let before = tree_contents(root.path());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let endpoints = InstallTestEndpoints::from_loopback_base_url(&base).unwrap();
            let version: axial_minecraft::VersionJson = serde_json::from_value(serde_json::json!({
                "id": "1.21.4", "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "arguments": {"game": [], "jvm": []}, "libraries": [],
                "downloads": {"client": {
                    "url": format!("{base}/unused-client.jar"),
                    "size": 7, "sha1": hex::encode(Sha1::digest(b"fixture"))
                }},
                "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21}
            }))
            .unwrap();
            let metadata = serde_json::to_vec(&version).unwrap();
            let expected_sha1 = hex::encode(Sha1::digest(&metadata));
            let manifest: axial_minecraft::manifest::VersionManifest =
                serde_json::from_value(serde_json::json!({
                    "latest": {"release": "1.21.4", "snapshot": "1.21.4"},
                    "versions": [{
                        "id": "1.21.4", "type": "release",
                        "url": format!("{base}/version.json"),
                        "sha1": expected_sha1,
                        "time": "2024-12-03T10:12:57+00:00",
                        "releaseTime": "2024-12-03T10:12:57+00:00",
                        "complianceLevel": 1
                    }]
                }))
                .unwrap();
            let manifest = serde_json::to_vec(&manifest).unwrap();
            let mut refused_metadata = metadata.clone();
            refused_metadata[0] ^= 1;
            assert_eq!(refused_metadata.len(), metadata.len());
            assert_ne!(hex::encode(Sha1::digest(&refused_metadata)), expected_sha1);
            let queue = open_queue(
                storage.clone(),
                library.clone(),
                exclusions.clone(),
                owner.clone(),
                runtime.clone(),
            )
            .unwrap()
            .with_test_endpoints(endpoints);
            let generation = library.snapshot().current.unwrap();
            (
                runtime,
                library_id,
                before,
                listener,
                queue,
                generation,
                manifest,
                refused_metadata,
            )
        })
        .catch_unwind()
        .await;
        let (runtime, library_id, before, listener, queue, generation, manifest, refused_metadata) =
            match preparation {
                Ok(prepared) => prepared,
                Err(panic) => {
                    eprintln!(
                        "Retained Vanilla fixture setup failure: {}",
                        root.keep().display()
                    );
                    std::panic::resume_unwind(panic);
                }
            };
        let (requested, observed) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(async move {
            let mut requested = Some(requested);
            let mut released = Some(released);
            let mut routes = Vec::new();
            for (path, body, held) in [
                ("/version_manifest_v2.json", manifest, false),
                ("/version.json", refused_metadata, true),
            ] {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(5), listener.accept())
                        .await
                        .expect("Vanilla provider request was not received")
                        .unwrap();
                let mut request = [0_u8; 4096];
                let mut length = 0;
                tokio::time::timeout(Duration::from_secs(2), async {
                    while !request[..length]
                        .windows(4)
                        .any(|bytes| bytes == b"\r\n\r\n")
                    {
                        assert!(
                            length < request.len(),
                            "provider request headers exceeded bound"
                        );
                        let read = socket.read(&mut request[length..]).await.unwrap();
                        assert!(read > 0, "provider request closed before its headers");
                        length += read;
                    }
                })
                .await
                .expect("provider request headers timed out");
                assert!(
                    request[..length].starts_with(format!("GET {path} HTTP/1.1\r\n").as_bytes())
                );
                routes.push(path);
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                tokio::time::timeout(Duration::from_secs(2), socket.write_all(headers.as_bytes()))
                    .await
                    .unwrap()
                    .unwrap();
                if held {
                    requested.take().unwrap().send(()).unwrap();
                    tokio::time::timeout(Duration::from_secs(8), released.take().unwrap())
                        .await
                        .expect("version metadata body was not released")
                        .unwrap();
                }
                // Checksum mismatch is non-retryable and cannot reach artifact/runtime preparation.
                match tokio::time::timeout(Duration::from_secs(2), socket.write_all(&body))
                    .await
                    .unwrap()
                {
                    Ok(()) => {}
                    Err(error)
                        if held
                            && matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe
                                    | std::io::ErrorKind::ConnectionReset
                            ) => {}
                    Err(error) => panic!("provider response failed: {error}"),
                }
            }
            routes
        });
        let mut caller = Some(tokio::spawn({
            let queue = queue.clone();
            async move {
                queue
                    .enqueue(InstallQueueRequest::Vanilla {
                        version_id: VERSION.into(),
                    })
                    .await
            }
        }));
        let mut started = None;
        let journey = std::panic::AssertUnwindSafe(async {
            let joined = tokio::time::timeout(Duration::from_secs(5), caller.as_mut().unwrap())
                .await
                .expect("queue admission did not return");
            drop(caller.take());
            let response = joined.unwrap().unwrap();
            started = response.started_install;
            let started = started
                .as_ref()
                .expect("queue admission omitted install identity")
                .clone();
            tokio::time::timeout(Duration::from_secs(5), observed)
                .await
                .expect("version metadata request was not observed")
                .unwrap();
            let status = queue.status(&started.install_id).unwrap();
            let active = queue
                .snapshot()
                .active
                .expect("accepted worker was not active");
            let accepted = owner.status();
            let pinned = library.snapshot().current.unwrap();
            let excluded = matches!(
                exclusions.try_acquire(
                    std::iter::empty::<String>(),
                    [library_artifact(&library_id)]
                ),
                Err(crate::tasks::ExclusionError::Busy)
            );
            let held = !server.is_finished();
            // Fresh install manifests do not publish a persistent or process-global cache.
            let unchanged_while_held = tree_contents(root.path()) == before;
            queue.close_admission();
            let held_shutdown = owner.shutdown(Duration::from_secs(2)).await;
            let receipted = owner
                .shutdown_receipt()
                .is_some_and(|receipt| receipt.belongs_to(&owner));
            let after_shutdown = queue.status(&started.install_id).unwrap();
            let body_still_held = !server.is_finished();
            move || {
                assert!(!status.done && status.outcome.is_none());
                assert_eq!(status.install_id, started.install_id);
                assert_eq!(status.operation_id, started.operation_id);
                assert_eq!(status.view_model.phase_id, "version_json");
                assert_eq!(active.queue_id, started.install_id);
                assert_eq!(active.install_item.version_id, "1.21.4");
                assert!(active.install_item.loader.is_none());
                assert!(accepted.unsettled.is_empty() && accepted.running.len() == 1);
                assert_eq!(pinned.generation, generation.generation);
                assert_eq!(pinned.library_id, generation.library_id);
                assert!(pinned.pins > generation.pins && excluded && held && body_still_held);
                assert!(unchanged_while_held);
                (held_shutdown, receipted, after_shutdown)
            }
        })
        .catch_unwind()
        .await;

        queue.close_admission();
        let released = release.send(());
        let shutdown = std::panic::AssertUnwindSafe(owner.shutdown(Duration::from_secs(15)))
            .catch_unwind()
            .await;
        let caller_joined = match caller.take() {
            Some(mut caller) => {
                match tokio::time::timeout(Duration::from_secs(5), &mut caller).await {
                    Ok(joined) => joined.is_ok(),
                    Err(_) => {
                        caller.abort();
                        let _ = tokio::time::timeout(Duration::from_secs(1), caller).await;
                        false
                    }
                }
            }
            None => true,
        };
        let observers = tokio::time::timeout(Duration::from_secs(5), queue.join_observers()).await;
        let server_result = match tokio::time::timeout(Duration::from_secs(18), &mut server).await {
            Ok(joined) => joined.ok(),
            Err(_) => {
                server.abort();
                let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
                None
            }
        };
        let final_state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let status = started
                .as_ref()
                .map(|started| queue.status(&started.install_id).unwrap());
            let reloaded = open_queue(
                storage,
                library.clone(),
                exclusions.clone(),
                owner.clone(),
                runtime.clone(),
            )
            .unwrap();
            let persisted = started
                .as_ref()
                .map(|started| reloaded.status(&started.install_id).unwrap());
            (
                status,
                persisted,
                queue.snapshot(),
                tree_contents(root.path()),
            )
        }));
        let receipt = owner.shutdown_receipt();
        let receipted = receipt
            .as_ref()
            .is_some_and(|receipt| receipt.belongs_to(&owner));
        let queue_preserved = receipt
            .as_ref()
            .map(|receipt| queue.preserve_shutdown(receipt));
        let idle = owner.status().is_idle();
        let unsettled = queue.has_unsettled_effects();
        let exclusion_released = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&library_id)],
            )
            .is_ok();
        let runtime_settled = runtime.settle();
        drop(receipt);
        drop(queue);
        drop(runtime);
        drop(owner);
        let pins = library.wait_for_pins(Duration::from_secs(2)).await;
        let preserved = if matches!(&shutdown, Ok(Ok(())))
            && matches!(&observers, Ok(Ok(())))
            && server_result.is_some()
            && caller_joined
            && receipted
            && idle
            && !unsettled
            && matches!(&queue_preserved, Some(Ok(())))
            && runtime_settled.is_ok()
            && pins.is_ok()
        {
            Some(library.try_preserve())
        } else {
            None
        };
        let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(
                released.is_ok(),
                "version metadata gate ended before cleanup"
            );
            assert!(
                matches!(shutdown, Ok(Ok(()))),
                "Vanilla worker did not join after checksum refusal release: {shutdown:?}"
            );
            assert!(caller_joined && matches!(observers, Ok(Ok(()))));
            assert_eq!(
                server_result.unwrap(),
                ["/version_manifest_v2.json", "/version.json"]
            );
            assert!(receipted && idle && !unsettled && exclusion_released);
            assert!(matches!(queue_preserved, Some(Ok(()))) && runtime_settled.is_ok());
            assert!(pins.is_ok() && matches!(preserved, Some(Ok(()))));
            let (status, persisted, snapshot, after) = final_state.unwrap();
            let status = status.expect("queue admission was not observed");
            assert!(status.done && snapshot.active.is_none() && snapshot.items.is_empty());
            assert_eq!(persisted.as_ref(), Some(&status));
            assert_eq!(after, before);
            let (held_shutdown, held_receipted, held_status) = match journey {
                Ok(verify) => verify(),
                Err(panic) => std::panic::resume_unwind(panic),
            };
            assert!(
                held_shutdown.is_ok() && held_receipted,
                "accepted Vanilla worker did not settle while version metadata body was withheld: {held_shutdown:?}"
            );
            assert!(held_status.done);
            assert_eq!(held_status.outcome, Some(InstallOutcome::Cancelled));
            assert_eq!(status, held_status);
        }));
        if let Err(panic) = verification {
            eprintln!(
                "Retained Vanilla metadata fixture: {}",
                root.keep().display()
            );
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test]
    async fn active_count_excludes_queued_and_terminal_and_counts_all_restored_content() {
        use crate::{
            instances::{
                create::{InstanceService, tests::create},
                directory::{InstanceDirectories, Registry},
            },
            network::{ClientConfig, ProviderClient},
        };

        let (_root, storage, library, exclusions, owner, queue) = fixture();
        storage
            .migrate(&[
                crate::instances::directory::MIGRATION,
                crate::instances::create::MIGRATION,
                crate::instances::delete::MIGRATION,
                crate::content::install::MIGRATION,
            ])
            .unwrap();
        let directories = InstanceDirectories::new(
            Registry::new(storage.clone()),
            library.clone(),
            exclusions.clone(),
        );
        let instances = InstanceService::new(directories.clone(), owner.clone());
        let first = create(&instances, "First census target").await;
        let second = create(&instances, "Second census target").await;
        let client = ProviderClient::new(ClientConfig::default()).unwrap();
        let queue = queue.with_content(
            Arc::new(ContentService::new(client.clone()).unwrap()),
            Arc::new(ContentMutations::new(directories, client, owner.clone())),
        );
        let mut ids = Vec::new();
        for (index, instance) in [&first, &first, &first, &second].into_iter().enumerate() {
            let request = InstallQueueRequest::Content {
                instance_id: instance.id.to_string(),
                label: format!("Remove census fixture {index}"),
                action: InstallQueueContentActionRequest::Uninstall {
                    canonical_ids: vec![format!("modrinth:fixture{index}")],
                },
            };
            let item = queue.resolve_target(&request).await.unwrap();
            ids.push(
                queue
                    .admit_locked(
                        &mut queue.inner.state.lock().unwrap(),
                        request,
                        item,
                        library.admit().unwrap(),
                        None,
                        false,
                    )
                    .unwrap(),
            );
        }
        assert_eq!(queue.snapshot().items.len(), 4);
        assert_eq!(queue.active_count(), 0);
        queue.remove(&ids[0]).await.unwrap();
        assert_eq!(
            queue.status(&ids[0]).unwrap().outcome,
            Some(InstallOutcome::Removed)
        );
        assert_eq!(queue.snapshot().items.len(), 3);
        assert_eq!(queue.active_count(), 0);

        for id in &ids[2..] {
            mark_running(&storage, id);
        }
        let runtime = queue.inner.runtime.clone();
        queue.close_admission();
        queue.shutdown_queued().unwrap();
        drop(queue);
        let restored =
            open_queue(storage, library.clone(), exclusions, owner.clone(), runtime).unwrap();
        let snapshot = restored.snapshot();
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.items[0].queue_id, ids[1]);
        assert!(ids[2..].contains(&snapshot.active.unwrap().queue_id));
        for id in &ids[2..] {
            let status = restored.status(id).unwrap();
            assert!(!status.done);
            assert_eq!(status.view_model.phase_id, "settlement_required");
        }
        assert!(restored.status(&ids[0]).unwrap().done);
        assert_eq!(restored.active_count(), 2);
        restored.close_admission();
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();
        restored.join_observers().await.unwrap();
        drop(restored);
        library.try_preserve().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn queue_shutdown_releases_unpolled_observer_before_profile_reopen() {
        for schedule_observer in [false, true] {
            let (root, storage, library, exclusions, owner, isolated_queue) = fixture();
            drop(isolated_queue);
            let runtime = library.runtime_cache().unwrap();
            let queue = open_queue(
                storage,
                library.clone(),
                exclusions.clone(),
                owner.clone(),
                runtime.clone(),
            )
            .unwrap();
            assert_eq!(queue.join_observers().await, Err(InstallError::Busy));
            let pin = library.admit().unwrap();
            let blocker = exclusions
                .try_acquire(
                    std::iter::empty::<String>(),
                    [library_artifact(&pin.library_id().to_string())],
                )
                .unwrap();
            if schedule_observer {
                queue
                    .enqueue(InstallQueueRequest::Vanilla {
                        version_id: "1.21.4".into(),
                    })
                    .await
                    .unwrap();
                assert!(queue.inner.scheduling.load(Ordering::Acquire));
            }
            queue.close_admission();
            library.close_admission();
            assert_eq!(queue.join_observers().await, Err(InstallError::Busy));
            owner
                .shutdown(std::time::Duration::from_secs(1))
                .await
                .unwrap();
            let receipt = owner.shutdown_receipt().unwrap();
            let foreign = TaskOwner::new(1).unwrap();
            foreign.try_close_idle().unwrap();
            assert_eq!(
                queue.preserve_shutdown(&foreign.shutdown_receipt().unwrap()),
                Err(InstallError::Busy)
            );
            assert_eq!(queue.preserve_shutdown(&receipt), Err(InstallError::Busy));
            assert!(owner.status().is_idle());
            assert_eq!(
                queue.inner.scheduling.load(Ordering::Acquire),
                schedule_observer
            );
            if schedule_observer {
                let mut first_join = Box::pin(queue.join_observers());
                assert!(futures_util::poll!(&mut first_join).is_pending());
                let mut second_join = Box::pin(queue.join_observers());
                assert!(futures_util::poll!(&mut second_join).is_pending());
                drop(first_join);
                second_join.await.unwrap();
            } else {
                queue.join_observers().await.unwrap();
            }
            assert!(matches!(queue.observers(), Err(InstallError::Closed)));
            assert!(queue.inner.observers.lock().unwrap().tasks.is_empty());
            queue.preserve_shutdown(&receipt).unwrap();
            queue.preserve_shutdown(&receipt).unwrap();
            drop(blocker);
            drop(pin);
            queue.shutdown_queued().unwrap();
            runtime.settle().unwrap();
            library.try_preserve().unwrap();
            drop(queue);
            drop(runtime);
            drop(library);
            let reopened = LibraryLifecycle::open(root.path());
            assert!(
                matches!(reopened, LibraryOpenOutcome::Ready(_)),
                "queue observer={schedule_observer}: {reopened:?}"
            );
        }
    }

    #[tokio::test]
    async fn failures_are_listed_newest_first_until_superseded_or_dismissed() {
        use axial_minecraft::loaders::{build_id_for, installed_version_id_for};

        let (_root, _storage, library, _exclusions, _owner, queue) = fixture();
        let item = |component: LoaderComponentId| InstallItem {
            version_id: installed_version_id_for(component, "1.20.1", "0.19.5").unwrap(),
            loader: Some(InstallLoaderItem {
                component_id: component,
                build_id: build_id_for(component, "1.20.1", "0.19.5"),
                minecraft_version: "1.20.1".into(),
                loader_version: "0.19.5".into(),
            }),
            content: None,
        };
        let run = |component: LoaderComponentId, outcome: InstallOutcome| {
            let item = item(component);
            let (id, queued, active) = {
                let mut state = queue.inner.state.lock().unwrap();
                let id = queue
                    .admit_locked(
                        &mut state,
                        InstallQueueRequest::Loader {
                            component_id: component,
                            build_id: item.loader.as_ref().unwrap().build_id.clone(),
                        },
                        item.clone(),
                        library.admit().unwrap(),
                        None,
                        false,
                    )
                    .unwrap();
                let queued = project(&state);
                state.queued.retain(|queued| queued != &id);
                state.active = Some(id.clone());
                (id, queued, project(&state))
            };
            for view in [queued, active] {
                assert!(view.failures.iter().all(|f| f.install_item != item));
            }
            let error = (outcome == InstallOutcome::Failed).then_some(InstallError::Failed);
            queue.complete(&id, outcome, error, None);
        };
        let labels = |queue: &InstallQueue| {
            queue
                .snapshot()
                .failures
                .into_iter()
                .map(|failure| failure.label)
                .collect::<Vec<_>>()
        };
        run(LoaderComponentId::Fabric, InstallOutcome::Failed);
        run(LoaderComponentId::Quilt, InstallOutcome::Failed);
        run(LoaderComponentId::Fabric, InstallOutcome::Failed);
        assert_eq!(
            labels(&queue),
            [
                "Fabric 0.19.5 for Minecraft 1.20.1",
                "Quilt 0.19.5 for Minecraft 1.20.1"
            ]
        );
        run(LoaderComponentId::Fabric, InstallOutcome::Succeeded);
        assert_eq!(labels(&queue), ["Quilt 0.19.5 for Minecraft 1.20.1"]);

        let failure = queue.snapshot().failures.remove(0);
        let revision = queue.snapshot().revision;
        assert!(
            queue
                .dismiss_failure(&failure.operation_id)
                .failures
                .is_empty()
        );
        let dismissed = queue.snapshot();
        assert!(dismissed.revision > revision);
        assert_eq!(
            queue.dismiss_failure(&failure.operation_id).revision,
            dismissed.revision
        );
    }

    #[tokio::test]
    async fn loader_queue_labels_preserve_identity_across_queued_active_and_failed_views() {
        use axial_minecraft::loaders::{build_id_for, installed_version_id_for};

        let (_root, _storage, library, _exclusions, _owner, queue) = fixture();
        for (component, name) in [
            (LoaderComponentId::Fabric, "Fabric"),
            (LoaderComponentId::Quilt, "Quilt"),
            (LoaderComponentId::Forge, "Forge"),
            (LoaderComponentId::NeoForge, "NeoForge"),
        ] {
            let item = InstallItem {
                version_id: installed_version_id_for(component, "1.20.1", "0.19.5").unwrap(),
                loader: Some(InstallLoaderItem {
                    component_id: component,
                    build_id: build_id_for(component, "1.20.1", "0.19.5"),
                    minecraft_version: "1.20.1".into(),
                    loader_version: "0.19.5".into(),
                }),
                content: None,
            };
            assert!(item.version_id.starts_with("loader-v2-"));
            let expected = format!("{name} 0.19.5 for Minecraft 1.20.1");
            let id = {
                let mut state = queue.inner.state.lock().unwrap();
                let id = queue
                    .admit_locked(
                        &mut state,
                        InstallQueueRequest::Loader {
                            component_id: component,
                            build_id: item.loader.as_ref().unwrap().build_id.clone(),
                        },
                        item.clone(),
                        library.admit().unwrap(),
                        None,
                        false,
                    )
                    .unwrap();
                let queued = project(&state).items.pop().unwrap();
                assert_eq!(queued.label, expected);
                assert_eq!(queued.title, expected);
                assert_eq!(queued.install_item, item);
                assert_eq!(state.queued.pop_front().as_deref(), Some(id.as_str()));
                state.active = Some(id.clone());
                let active = project(&state).active.unwrap();
                assert_eq!(active.label, expected);
                assert_eq!(active.title, expected);
                assert_eq!(active.install_item, item);
                id
            };
            queue.complete(
                &id,
                InstallOutcome::Failed,
                Some(InstallError::Failed),
                None,
            );
            let failure = queue.snapshot().failures.remove(0);
            assert_eq!(failure.label, expected);
            assert_eq!(failure.install_item, item);
        }
    }

    #[test]
    fn install_labels_preserve_vanilla_and_content_wording() {
        let mut item = InstallItem {
            version_id: " 1.20.1 ".into(),
            loader: None,
            content: None,
        };
        assert_eq!(item_label(&item), "Minecraft 1.20.1");
        item.version_id = " ".into();
        assert_eq!(item_label(&item), "Minecraft");
        item.loader = Some(InstallLoaderItem {
            component_id: LoaderComponentId::Fabric,
            build_id: "opaque-build".into(),
            minecraft_version: " ".into(),
            loader_version: " ".into(),
        });
        assert_eq!(item_label(&item), "Fabric loader");
        item.content = Some(InstallContentItem {
            instance_id: "instance".into(),
            label: "Install selected resource packs".into(),
            action: InstallQueueContentActionRequest::Uninstall {
                canonical_ids: vec!["pack".into()],
            },
        });
        assert_eq!(item_label(&item), "Install selected resource packs");
    }

    pub(crate) async fn install_ready_fixture(queue: &InstallQueue, version: &str) {
        install_ready_fixture_using(queue, version, |operation| async move {
            axial_minecraft::download::publish_managed_install_fixture_for_test(operation, version)
                .await
        })
        .await;
    }

    #[cfg(unix)]
    pub(crate) async fn install_ready_fixture_with_client(
        queue: &InstallQueue,
        version: &str,
        client: Vec<u8>,
    ) {
        install_ready_fixture_using(queue, version, |operation| async move {
            axial_minecraft::download::publish_managed_install_fixture_with_client_for_test(
                operation, version, client,
            )
            .await
        })
        .await;
    }

    async fn install_ready_fixture_using<Publish, Publication>(
        queue: &InstallQueue,
        version: &str,
        publish: Publish,
    ) where
        Publish: FnOnce(axial_minecraft::managed_path::ManagedLibraryOperation) -> Publication,
        Publication: std::future::Future<
                Output = Result<axial_minecraft::KnownGoodInstallReceipt, DownloadError>,
            >,
    {
        assert!(queue.snapshot().active.is_none());
        assert!(queue.snapshot().items.is_empty());
        let pin = queue.inner.library.admit().unwrap();
        let _writer = queue
            .inner
            .exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let accepted = queue
            .enqueue(InstallQueueRequest::Vanilla {
                version_id: version.into(),
            })
            .await
            .unwrap();
        let id = accepted.started_install.unwrap().install_id;
        {
            let mut state = queue.inner.state.lock().unwrap();
            assert_eq!(state.queued.pop_front().as_deref(), Some(id.as_str()));
            state.active = Some(id.clone());
        }
        let operation = pin.managed_library().unwrap();
        let receipt = publish(operation).await.unwrap();
        queue.record_version(&pin, receipt).await.unwrap();
        queue.complete(&id, InstallOutcome::Succeeded, None, None);
        let ready = queue.ready_version(&pin, version).await.unwrap();
        assert_eq!(ready.version().id, version);
        crate::install::artifacts::tests::admitted(|workers| ready.revalidate(workers)).unwrap();
    }

    #[cfg(unix)]
    pub(crate) async fn interrupted_setup_fixture(
        queue: &InstallQueue,
        work: &SetupWork,
    ) -> (InstallQueue, String) {
        let request = work.request();
        let item = queue.resolve_target(&request).await.unwrap();
        let id = {
            let mut state = queue.inner.state.lock().unwrap();
            let id = queue
                .admit_locked(
                    &mut state,
                    request,
                    item,
                    work.instance().generation().clone(),
                    None,
                    false,
                )
                .unwrap();
            mark_running(&queue.inner.storage, &id);
            id
        };
        queue.close_admission();
        queue.shutdown_queued().unwrap();
        let restored = open_queue(
            queue.inner.storage.clone(),
            queue.inner.library.clone(),
            queue.inner.exclusions.clone(),
            queue.inner.owner.clone(),
            queue.inner.runtime.clone(),
        )
        .unwrap();
        (restored, id)
    }

    #[tokio::test]
    async fn terminal_worker_release_publishes_new_registry_revision() {
        let (_root, _storage, library, exclusions, owner, queue) = fixture();
        let pin = library.admit().unwrap();
        let artifact = library_artifact(&pin.library_id().to_string());
        let lease = exclusions
            .try_acquire(["setup-target"], [artifact.clone()])
            .unwrap();
        let request = InstallQueueRequest::Vanilla {
            version_id: "1.21.4".into(),
        };
        let item = queue.resolve_target(&request).await.unwrap();
        let id = {
            let mut state = queue.inner.state.lock().unwrap();
            let id = queue
                .admit_locked(&mut state, request, item, pin.clone(), None, false)
                .unwrap();
            assert_eq!(state.queued.pop_front().as_deref(), Some(id.as_str()));
            state.active = Some(id.clone());
            id
        };
        let worker_queue = queue.clone();
        let worker_id = id.clone();
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let worker_release = release.clone();
        let (completed, completion) = tokio::sync::oneshot::channel();
        let task = owner
            .try_spawn((pin, lease), move |_| async move {
                worker_queue.complete(&worker_id, InstallOutcome::Cancelled, None, None);
                completed.send(()).unwrap();
                worker_release.acquire_owned().await.unwrap().forget();
            })
            .unwrap();
        let joined_queue = queue.clone();
        let joined_id = id.clone();
        let waiter = tokio::spawn(async move { joined_queue.join_worker(&joined_id, task).await });
        completion.await.unwrap();
        let (terminal, mut changes) = queue.subscribe();
        assert!(queue.status(&id).unwrap().done);
        assert!(terminal.active.is_none());
        assert!(
            exclusions
                .try_acquire(["setup-target"], [artifact.clone()])
                .is_err()
        );
        release.add_permits(1);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while changes.borrow_and_update().registry_revision == terminal.registry_revision {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(exclusions.try_acquire(["setup-target"], [artifact]).is_ok());
        waiter.await.unwrap();
        assert!(owner.status().is_idle());
        queue.close_admission();
        queue.shutdown_queued().unwrap();
    }

    #[tokio::test]
    async fn ready_version_ids_are_display_only_and_library_scoped() {
        let (root, storage, library, exclusions, owner, queue) = fixture();
        let loader_id = axial_minecraft::loaders::installed_version_id_for(
            LoaderComponentId::Fabric,
            "1.21.4",
            "0.16.9",
        )
        .unwrap();
        install_ready_fixture(&queue, "1.21.4").await;
        install_ready_fixture(&queue, &loader_id).await;
        let pin = library.admit().unwrap();
        let scanned = crate::catalog::installed_versions(&pin.managed_library().unwrap(), None)
            .await
            .unwrap();
        let loader = scanned
            .versions
            .iter()
            .find(|version| version.id == loader_id)
            .unwrap();
        assert!(loader.launchable);
        assert_eq!(
            loader.loader.as_ref().unwrap().component_id,
            LoaderComponentId::Fabric
        );
        let other_root =
            tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let other_library = match LibraryLifecycle::open(other_root.path()) {
            LibraryOpenOutcome::Ready(library) => library,
            other => panic!("isolated library fixture: {other:?}"),
        };
        let other_queue = open_queue(
            storage,
            other_library.clone(),
            exclusions,
            owner.clone(),
            queue.runtime_cache().clone(),
        )
        .unwrap();
        install_ready_fixture(&other_queue, "other-library-version").await;
        let other_pin = other_library.admit().unwrap();
        assert_eq!(
            queue.ready_version_ids(&pin).unwrap(),
            BTreeSet::from(["1.21.4".into(), loader_id.clone()])
        );
        assert_eq!(
            queue.ready_version_ids(&other_pin).unwrap(),
            BTreeSet::from(["other-library-version".into()])
        );

        std::fs::write(
            root.path()
                .join(format!("versions/{loader_id}/{loader_id}.jar")),
            b"changed after activation",
        )
        .unwrap();
        assert_eq!(
            queue.ready_version_ids(&pin).unwrap(),
            BTreeSet::from(["1.21.4".into(), loader_id.clone()])
        );
        assert!(matches!(
            queue.ready_version(&pin, &loader_id).await,
            Err(InstallError::ClientJarCorrupt)
        ));
        queue.shutdown_queued().unwrap();
        other_queue.shutdown_queued().unwrap();
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn retry_moves_existing_and_new_intents_to_front_across_restart() {
        let (_root, storage, library, exclusions, owner, queue) = fixture();
        let pin = library.admit().unwrap();
        let blocker = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let mut original_ids = Vec::new();
        for version in ["first", "second", "third"] {
            let accepted = queue
                .enqueue(InstallQueueRequest::Vanilla {
                    version_id: version.into(),
                })
                .await
                .unwrap();
            original_ids.push(accepted.started_install.unwrap().install_id);
        }
        let retried = queue
            .retry(InstallQueueRequest::Vanilla {
                version_id: "second".into(),
            })
            .await
            .unwrap();
        assert_eq!(retried.started_install.unwrap().install_id, original_ids[1]);
        let new_retry = queue
            .retry(InstallQueueRequest::Vanilla {
                version_id: "new-retry".into(),
            })
            .await
            .unwrap();
        let expected = ["new-retry", "second", "first", "third"];
        assert_eq!(
            new_retry
                .items
                .iter()
                .map(|item| item.install_item.version_id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        queue.close_admission();
        queue.shutdown_queued().unwrap();
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner.clone(),
            queue.inner.runtime.clone(),
        )
        .unwrap();
        assert_eq!(
            restarted
                .snapshot()
                .items
                .iter()
                .map(|item| item.install_item.version_id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        restarted.close_admission();
        restarted.shutdown_queued().unwrap();
        drop(blocker);
        drop(pin);
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_unreadable_entry_is_shown_as_failed_and_the_others_stay() {
        let (_root, storage, library, exclusions, owner, queue) = fixture();
        let pin = library.admit().unwrap();
        let _blocker = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let mut ids = Vec::new();
        for version in ["unreadable", "waiting"] {
            let accepted = queue
                .enqueue(InstallQueueRequest::Vanilla {
                    version_id: version.into(),
                })
                .await
                .unwrap();
            ids.push(accepted.started_install.unwrap().install_id);
        }
        queue.close_admission();
        queue.shutdown_queued().unwrap();
        storage
            .transaction(|db| {
                db.execute(
                    "UPDATE install_queue SET request_json='{\"kind\":\"unknown\"}' WHERE id=?1",
                    [&ids[0]],
                )?;
                Ok::<_, InstallError>(())
            })
            .unwrap();
        let restarted = open_queue(
            storage,
            library,
            exclusions.clone(),
            owner,
            queue.inner.runtime.clone(),
        )
        .unwrap();
        let view = restarted.snapshot();
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0].install_item.version_id, "waiting");
        assert_eq!(view.failures.len(), 1);
        assert_eq!(view.failures[0].install_item.version_id, "unreadable");
        assert_eq!(restarted.status(&ids[0]), Err(InstallError::NotFound));
        restarted.close_admission();
        restarted.shutdown_queued().unwrap();
    }

    #[tokio::test]
    async fn setup_retry_restores_prerequisite_order_and_removal_only_deletes_pristine_instances() {
        use crate::{
            instances::{
                create::InstanceService,
                directory::{InstanceDirectories, Registry},
            },
            network::{ClientConfig, ProviderClient},
        };
        for user_edit in [false, true] {
            let (_root, storage, library, exclusions, owner, queue) = fixture();
            storage
                .migrate(&[
                    crate::instances::directory::MIGRATION,
                    crate::instances::create::MIGRATION,
                    crate::instances::delete::MIGRATION,
                    crate::content::install::MIGRATION,
                ])
                .unwrap();
            let directories = InstanceDirectories::new(
                Registry::new(storage.clone()),
                library.clone(),
                exclusions.clone(),
            );
            let instances = Arc::new(InstanceService::new(directories.clone(), owner.clone()));
            let client = ProviderClient::new(ClientConfig::default()).unwrap();
            let content = Arc::new(ContentService::new(client.clone()).unwrap());
            let mutations = Arc::new(ContentMutations::new(directories, client, owner.clone()));
            let work = crate::instances::setup::tests::pending_content_work(
                instances.clone(),
                content.clone(),
                mutations.clone(),
            )
            .await;
            let instance_id = work.instance().record().instance.id.clone();
            let directory = work.instance().game_directory().read_projection().unwrap();
            if user_edit {
                std::fs::write(directory.join("notes.txt"), b"Keep these notes").unwrap();
            }
            let blocker = exclusions
                .try_acquire(
                    std::iter::empty::<String>(),
                    [library_artifact(
                        &work.instance().generation().library_id().to_string(),
                    )],
                )
                .unwrap();
            let queue = queue.with_content(content.clone(), mutations.clone());
            let accepted = queue
                .enqueue_setup_content(work.request(), work.prerequisite(), work.clone())
                .await
                .unwrap();
            let content_id = accepted.started_install.unwrap().install_id;
            let runtime_id = accepted
                .items
                .iter()
                .find(|item| item.kind == InstallKind::Vanilla)
                .unwrap()
                .queue_id
                .clone();
            queue.remove(&runtime_id).await.unwrap();
            queue.close_admission();
            queue.shutdown_queued().unwrap();
            let restarted = open_queue(
                storage.clone(),
                library,
                exclusions,
                owner.clone(),
                queue.inner.runtime.clone(),
            )
            .unwrap()
            .with_content(content, mutations);
            restarted
                .retry(InstallQueueRequest::Vanilla {
                    version_id: "unrelated".into(),
                })
                .await
                .unwrap();
            let resumed = restarted
                .retry_setup_content(work.request(), work.prerequisite(), work.clone())
                .await
                .unwrap();
            assert_eq!(resumed.started_install.unwrap().install_id, content_id);
            assert_eq!(
                resumed
                    .items
                    .iter()
                    .map(|item| item.kind)
                    .collect::<Vec<_>>(),
                [
                    InstallKind::Vanilla,
                    InstallKind::Content,
                    InstallKind::Vanilla
                ]
            );
            assert_eq!(resumed.items[0].install_item.version_id, "1.21.4");
            assert_eq!(resumed.items[2].install_item.version_id, "unrelated");
            let revision = restarted.snapshot().registry_revision;
            let removed = restarted.remove(&content_id).await.unwrap();
            assert!(removed.registry_revision > revision);
            assert_eq!(
                restarted.status(&content_id).unwrap().outcome,
                Some(InstallOutcome::Removed)
            );
            if user_edit {
                assert!(removed.removed_instance_id.is_none());
                assert!(instances.registry().get_live(&instance_id).is_ok());
                assert!(crate::instances::setup::has_pending(&storage, &instance_id).unwrap());
                assert_eq!(
                    std::fs::read(directory.join("notes.txt")).unwrap(),
                    b"Keep these notes"
                );
            } else {
                assert_eq!(
                    removed.removed_instance_id.as_deref(),
                    Some(instance_id.as_str())
                );
                assert!(instances.registry().get_live(&instance_id).is_err());
                assert!(!crate::instances::setup::has_pending(&storage, &instance_id).unwrap());
                assert!(!directory.exists());
            }
            restarted.close_admission();
            restarted.shutdown_queued().unwrap();
            drop(work);
            drop(blocker);
            owner
                .shutdown(std::time::Duration::from_secs(1))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn content_restart_without_receipt_never_invents_installed_success() {
        use crate::{
            instances::directory::{InstanceDirectories, Registry},
            network::{ClientConfig, ProviderClient},
        };
        let (_root, storage, library, exclusions, owner, queue) = fixture();
        storage
            .migrate(&[
                crate::instances::directory::MIGRATION,
                crate::instances::create::MIGRATION,
                crate::content::install::MIGRATION,
            ])
            .unwrap();
        let pin = library.admit().unwrap();
        let blocker = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let accepted = queue
            .enqueue(InstallQueueRequest::Vanilla {
                version_id: "content-target".into(),
            })
            .await
            .unwrap();
        let id = accepted.started_install.unwrap().install_id;
        let action = InstallQueueContentActionRequest::Uninstall {
            canonical_ids: vec!["modrinth:fixture".into()],
        };
        let instance_id = InstanceId::new().to_string();
        let request = InstallQueueRequest::Content {
            instance_id: instance_id.clone(),
            label: "Remove fixture".into(),
            action: action.clone(),
        };
        let item = InstallItem {
            version_id: "content-target".into(),
            loader: None,
            content: Some(InstallContentItem {
                instance_id,
                label: "Remove fixture".into(),
                action,
            }),
        };
        storage.transaction(|db| {
            db.execute("UPDATE install_queue SET request_json=?1,target_json=?2,phase='running' WHERE id=?3", params![serde_json::to_string(&request).unwrap(), serde_json::to_string(&item).unwrap(), id])?;
            Ok::<_, StorageError>(())
        }).unwrap();
        queue.close_admission();
        queue.shutdown_queued().unwrap();
        let client = ProviderClient::new(ClientConfig::default()).unwrap();
        let content = Arc::new(ContentService::new(client.clone()).unwrap());
        let mutations = Arc::new(ContentMutations::new(
            InstanceDirectories::new(
                Registry::new(storage.clone()),
                library.clone(),
                exclusions.clone(),
            ),
            client,
            owner.clone(),
        ));
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner.clone(),
            queue.inner.runtime.clone(),
        )
        .unwrap()
        .with_content(content, mutations);
        assert_eq!(
            restarted.status(&id).unwrap().view_model.phase_id,
            "settlement_required"
        );
        let mut occupied = Vec::new();
        for _ in 0..4 {
            let (release, wait) = tokio::sync::oneshot::channel();
            let task = owner
                .try_spawn((), move |_| async move {
                    let _ = wait.await;
                })
                .unwrap();
            occupied.push((release, task));
        }
        assert_eq!(
            restarted.recover_interrupted().await,
            Err(InstallError::Closed)
        );
        assert_eq!(
            restarted.status(&id).unwrap().view_model.phase_id,
            "settlement_required"
        );
        assert!(restarted.snapshot().active.is_some());
        for (release, task) in occupied {
            release.send(()).unwrap();
            task.join().await.unwrap();
        }
        restarted.recover_interrupted().await.unwrap();
        let status = restarted.status(&id).unwrap();
        assert_eq!(status.outcome, Some(InstallOutcome::Failed));
        assert_eq!(
            status.failure_view_model.unwrap().summary,
            InstallError::ContentInterrupted.to_string()
        );
        assert_eq!(restarted.snapshot().registry_revision, 2);
        assert!(restarted.snapshot().active.is_none());
        restarted.close_admission();
        restarted.shutdown_queued().unwrap();
        drop(blocker);
        drop(pin);
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn settled_failure_telemetry_is_consent_gated_and_emitted_once() {
        for enabled in [false, true] {
            let (_root, _storage, library, exclusions, _owner, queue) = fixture();
            // Exercise only the terminal coordination boundary, without
            // running a provider or claiming a payload publication fixture.
            let pin = library.admit().unwrap();
            let _blocker = exclusions
                .try_acquire(
                    std::iter::empty::<String>(),
                    [library_artifact(&pin.library_id().to_string())],
                )
                .unwrap();
            let telemetry = Telemetry::configured_for_test();
            if enabled {
                telemetry
                    .consent_change()
                    .await
                    .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
            }
            let queue = queue.with_telemetry(telemetry.clone());
            assert!(matches!(
                queue
                    .enqueue(InstallQueueRequest::Vanilla {
                        version_id: "../private-canary".into()
                    })
                    .await,
                Err(InstallError::InvalidRequest)
            ));
            assert!(telemetry.queued_events_for_test().is_empty());
            let accepted = queue
                .enqueue(InstallQueueRequest::Vanilla {
                    version_id: "settled-failure-fixture".into(),
                })
                .await
                .unwrap();
            let id = accepted.items[0].queue_id.clone();
            {
                let mut state = queue.inner.state.lock().unwrap();
                assert_eq!(state.queued.pop_front().as_deref(), Some(id.as_str()));
                state.active = Some(id.clone());
            }
            assert!(telemetry.queued_events_for_test().is_empty());
            queue.complete(
                &id,
                InstallOutcome::Failed,
                Some(InstallError::Failed),
                None,
            );
            let expected = if enabled {
                vec![TelemetryEvent::ErrorCaptured {
                    kind: TelemetryErrorKind::InstallFailed,
                }]
            } else {
                Vec::new()
            };
            assert_eq!(telemetry.queued_events_for_test(), expected);
            if !enabled {
                // Opting in later must not replay an opted-out terminal event.
                telemetry
                    .consent_change()
                    .await
                    .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
            }

            queue.complete(
                &id,
                InstallOutcome::Failed,
                Some(InstallError::Storage),
                None,
            );
            for _ in 0..3 {
                let _ = queue.snapshot();
                assert_eq!(
                    queue.status(&id).unwrap().outcome,
                    Some(InstallOutcome::Failed)
                );
            }
            let cancelled = queue
                .enqueue(InstallQueueRequest::Vanilla {
                    version_id: "cancelled-fixture".into(),
                })
                .await
                .unwrap();
            let cancelled_id = cancelled.items[0].queue_id.clone();
            {
                let mut state = queue.inner.state.lock().unwrap();
                assert_eq!(
                    state.queued.pop_front().as_deref(),
                    Some(cancelled_id.as_str())
                );
                state.active = Some(cancelled_id.clone());
            }
            queue.complete(&cancelled_id, InstallOutcome::Cancelled, None, None);
            assert_eq!(telemetry.queued_events_for_test(), expected);
            queue.shutdown_queued().unwrap();
        }
    }

    #[tokio::test]
    async fn malformed_recorded_client_digest_is_not_reported_as_corrupt_bytes() {
        let (root, storage, library, _exclusions, owner, queue) = fixture();
        let version = "recorded-digest-fixture";
        install_ready_fixture(&queue, version).await;
        let pin = library.admit().unwrap();
        assert!(queue.ready_version(&pin, version).await.is_ok());
        let relative = format!("versions/{version}/{version}.jar");
        let client = root.path().join(&relative);
        let before = std::fs::read(&client).unwrap();
        storage.transaction(|db| {
            let encoded: String = db.query_row(
                "SELECT inventory_json FROM installed_versions WHERE library_id=?1 AND version_id=?2",
                params![pin.library_id().to_string(), version], |row| row.get(0),
            )?;
            let mut inventory: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            let entry = inventory["files"].as_array_mut().unwrap().iter_mut()
                .find(|entry| entry["path"] == relative).unwrap();
            entry["sha1"] = serde_json::Value::String("z".repeat(40));
            assert_eq!(db.execute(
                "UPDATE installed_versions SET inventory_json=?1 WHERE library_id=?2 AND version_id=?3",
                params![inventory.to_string(), pin.library_id().to_string(), version],
            )?, 1);
            Ok::<_, InstallError>(())
        }).unwrap();
        let observed = queue.ready_version(&pin, version).await;
        let after = std::fs::read(&client).unwrap();
        queue.shutdown_queued().unwrap();
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();

        assert_eq!(after, before);
        assert!(
            matches!(observed, Err(InstallError::NotReady)),
            "{observed:?}"
        );
    }

    #[tokio::test]
    async fn ready_inventory_is_reused_only_while_every_revision_holds() {
        let (root, storage, library, exclusions, owner, queue) = fixture();
        let version = "retained-inventory-fixture";
        install_ready_fixture(&queue, version).await;
        let runtime = queue.runtime_cache().clone();
        queue.shutdown_queued().unwrap();
        drop(queue);
        let queue =
            open_queue(storage, library.clone(), exclusions, owner.clone(), runtime).unwrap();
        let pin = library.admit().unwrap();
        let activity = queue.work.begin_activity(|_| Ok::<_, ()>(1), ()).unwrap();
        let _ = queue.warm_version(&pin, version, version).await;
        let deferred = queue.inner.inventories.len() == 0;
        drop(activity);
        let (_, warmed) = queue.warm_version(&pin, version, version).await.unwrap();
        let warmed = warmed.unwrap();
        let hint = queue
            .inner
            .inventories
            .launch_hint(&pin, version, version)
            .is_some();
        assert!(deferred && hint);
        let mut first = queue.ready_version(&pin, version).await.unwrap();
        assert_eq!(queue.inner.inventories.len(), 1);
        let entries = first.retain_inventory().unwrap().entry_count();
        let mut budget = artifacts::InventoryBudget::projection();
        budget
            .reserve_checks(artifacts::MAX_INVENTORY_ENTRIES as u64 - entries)
            .unwrap();
        let budget = Arc::new(Mutex::new(budget));
        let reused = queue
            .inspect_version(
                &pin,
                version,
                artifacts::Inspection::Reverified,
                true,
                Some(budget.clone()),
                None,
            )
            .await
            .unwrap()
            .into_ready()
            .unwrap();
        let exhausted = budget.lock().unwrap().reserve_checks(1);
        assert!(matches!(exhausted, Err(InstallError::AtCapacity)));
        assert!(std::ptr::eq(reused.version(), first.version()));
        assert_eq!(reused.client_jar(), first.client_jar());
        let projection = pin.read_projection().unwrap();
        let mut env = axial_minecraft::default_environment();
        let inputs = reused.launch_inputs(&projection, &env).unwrap();
        assert!(std::ptr::eq(
            inputs,
            warmed.launch_inputs(&projection, &env).unwrap()
        ));
        assert_eq!(
            inputs.classpath,
            axial_minecraft::build_classpath(
                &axial_minecraft::resolve_libraries(reused.version(), &projection, &env),
                Some(reused.client_jar())
            )
            .unwrap()
        );
        assert!(
            reused
                .launch_inputs(&projection.join("different"), &env)
                .is_none()
        );
        env.features.insert("has_custom_resolution".into(), true);
        assert!(reused.launch_inputs(&projection, &env).is_none());
        assert!(
            crate::install::artifacts::tests::admitted(|workers| reused.revalidate(workers))
                .is_ok()
        );
        drop((warmed, first, reused));
        std::fs::write(
            root.path()
                .join(format!("versions/{version}/{version}.jar")),
            b"changed",
        )
        .unwrap();
        let observed = queue.ready_version(&pin, version).await;
        let retained = queue.inner.inventories.len();
        queue.shutdown_queued().unwrap();
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();

        assert_eq!(retained, 0);
        assert!(
            matches!(observed, Err(InstallError::ClientJarCorrupt)),
            "{observed:?}"
        );
    }

    #[tokio::test]
    async fn parallel_ready_inventory_reports_the_earliest_sorted_refusal() {
        use axial_resource::PhysicalWorkClass;
        use sha1::Digest;
        if !super::super::artifacts::tests::preparation_child(
            "install::queue::tests::parallel_ready_inventory_reports_the_earliest_sorted_refusal",
        )
        .await
        {
            return;
        }
        let (root, storage, library, _exclusions, owner, queue) = fixture();
        let version = "parallel-inventory-fixture";
        install_ready_fixture(&queue, version).await;
        let pin = library.admit().unwrap();
        let index = "assets/indexes/parallel-ranges.json";
        let mut files = vec![(index.to_owned(), b"{}".to_vec())];
        files.extend((0..600).map(|entry| {
            (
                format!("assets/objects/{:02x}/object-{entry:04}", entry % 256),
                b"x".to_vec(),
            )
        }));
        storage.transaction(|db| {
            let encoded: String = db.query_row(
                "SELECT inventory_json FROM installed_versions WHERE library_id=?1 AND version_id=?2",
                params![pin.library_id().to_string(), version], |row| row.get(0),
            )?;
            let mut inventory: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            for (path, bytes) in &files {
                let target = root.path().join(path);
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(target, bytes).unwrap();
                inventory["files"].as_array_mut().unwrap().push(serde_json::json!({
                    "path": path, "sha1": hex::encode(sha1::Sha1::digest(bytes)), "size": bytes.len(),
                }));
            }
            assert_eq!(db.execute(
                "UPDATE installed_versions SET inventory_json=?1 WHERE library_id=?2 AND version_id=?3",
                params![inventory.to_string(), pin.library_id().to_string(), version],
            )?, 1);
            Ok::<_, InstallError>(())
        }).unwrap();
        let idle = queue.work.snapshot(PhysicalWorkClass::Foreground);
        let warm = queue.ready_version(&pin, version).await.map(drop);
        let retained = queue.inner.inventories.len();

        // The index sorts into the first range and the client into the last.
        let client = root
            .path()
            .join(format!("versions/{version}/{version}.jar"));
        let client_bytes = std::fs::read(&client).unwrap();
        let moved_index = root.path().join("parallel-ranges.json");
        std::fs::rename(root.path().join(index), &moved_index).unwrap();
        std::fs::write(&client, b"changed client payload").unwrap();
        let earliest = queue.ready_version(&pin, version).await.map(drop);
        let forgotten = queue.inner.inventories.len();
        std::fs::rename(&moved_index, root.path().join(index)).unwrap();
        let last = queue.ready_version(&pin, version).await.map(drop);
        std::fs::write(&client, &client_bytes).unwrap();
        let restored = queue.ready_version(&pin, version).await.map(drop);
        let settled = queue.work.snapshot(PhysicalWorkClass::Foreground);
        queue.shutdown_queued().unwrap();
        owner
            .shutdown(std::time::Duration::from_secs(1))
            .await
            .unwrap();

        assert_eq!((warm, retained), (Ok(()), 1));
        assert_eq!(earliest, Err(InstallError::AssetIndexMissing));
        assert_eq!(
            forgotten, 0,
            "a failed warm recheck forgets the retained inventory"
        );
        assert_eq!(last, Err(InstallError::ClientJarCorrupt));
        assert_eq!(restored, Ok(()));
        assert_eq!(settled, idle);
    }

    #[tokio::test]
    async fn queued_removal_has_no_payload_effect_and_persists_terminal_status() {
        let (root, storage, library, exclusions, owner, queue) = fixture();
        let pin = library.admit().unwrap();
        let blocker = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let before = std::fs::read_dir(root.path()).unwrap().count();
        let queued = queue
            .enqueue(InstallQueueRequest::Vanilla {
                version_id: "queued-fixture".into(),
            })
            .await
            .unwrap();
        assert!(queued.active.is_none());
        assert_eq!(queued.items.len(), 1);
        let id = queued.items[0].queue_id.clone();
        assert_eq!(queued.items[0].remove_action.action, "remove_from_queue");
        assert!(queue.remove(&id).await.unwrap().items.is_empty());
        assert_eq!(
            queue.status(&id).unwrap().outcome,
            Some(InstallOutcome::Removed)
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), before);
        drop(blocker);
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner,
            queue.runtime_cache().clone(),
        )
        .unwrap();
        assert_eq!(
            restarted.status(&id).unwrap().outcome,
            Some(InstallOutcome::Removed)
        );
    }

    #[tokio::test]
    async fn an_interrupted_install_runs_again_before_the_rest_of_the_queue() {
        let (_root, storage, library, exclusions, owner, queue) = fixture();
        let pin = library.admit().unwrap();
        let writer = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        for version_id in ["interrupted", "waiting"] {
            queue
                .enqueue(InstallQueueRequest::Vanilla {
                    version_id: version_id.into(),
                })
                .await
                .unwrap();
        }
        queue
            .retry(InstallQueueRequest::Vanilla {
                version_id: "waiting".into(),
            })
            .await
            .unwrap();
        let interrupted = queue.snapshot().items[1].queue_id.clone();
        mark_running(&storage, &interrupted);
        queue.shutdown_queued().unwrap();
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner,
            queue.runtime_cache().clone(),
        )
        .unwrap();
        restarted.recover_interrupted().await.unwrap();
        assert!(!restarted.has_unsettled_effects());
        let waiting = restarted.snapshot().items;
        assert_eq!(waiting.len(), 2);
        assert_eq!(waiting[0].queue_id, interrupted);
        assert_eq!(waiting[0].install_item.version_id, "interrupted");
        restarted.remove(&interrupted).await.unwrap();
        restarted.shutdown_queued().unwrap();
        drop(writer);
    }

    #[cfg(unix)]
    const FD_FIXTURE_CHILD: &str = "AXIAL_INSTALL_FD_FIXTURE_CHILD";

    #[cfg(unix)]
    pub(crate) fn bounded_fd_child_command() -> std::process::Command {
        use std::os::unix::process::CommandExt;

        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "install::queue::tests::large_install_inventory_uses_bounded_file_descriptors",
                "--nocapture",
            ])
            .env(FD_FIXTURE_CHILD, "1");
        // Limit only the isolated child; parallel tests retain their own
        // process limits. No installed/user directory enters this fixture.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: 128,
                    rlim_max: 128,
                };
                if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn large_install_inventory_uses_bounded_file_descriptors() {
        use sha1::Digest;
        if std::env::var_os(FD_FIXTURE_CHILD).is_none() {
            let result = bounded_fd_child_command().output().unwrap();
            assert!(
                result.status.success(),
                "bounded-FD fixture failed: {} {}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let (root, _storage, library, exclusions, _owner, _queue) = fixture();
        let pin = library.admit().unwrap();
        let _writer = exclusions
            .try_acquire(
                std::iter::empty::<String>(),
                [library_artifact(&pin.library_id().to_string())],
            )
            .unwrap();
        let operation = pin.managed_library().unwrap();
        let version = "bounded-file-descriptors";
        let receipt =
            axial_minecraft::download::publish_managed_install_fixture_for_test(operation, version)
                .await
                .unwrap();
        let mut projection = ActivatedVersion::from_receipt(&receipt);
        for index in 0..512 {
            let relative = format!("assets/objects/fixture-{:04}/object-{index:04}", index / 4);
            let target = root.path().join(&relative);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, b"x").unwrap();
            projection
                .files
                .push(super::super::artifacts::ActivatedFile {
                    path: relative,
                    sha1: hex::encode(sha1::Sha1::digest(b"x")),
                    size: 1,
                });
        }
        let receipt =
            crate::install::artifacts::tests::admitted(|workers| projection.verify(pin, workers))
                .expect("512 observed assets below 128 descriptor limit");
        crate::install::artifacts::tests::admitted(|workers| receipt.revalidate(workers)).unwrap();
    }
    fn mark_running(storage: &MetadataStore, id: &str) {
        storage
            .transaction(|db| {
                db.execute("UPDATE install_queue SET phase='running' WHERE id=?1", [id])?;
                Ok::<_, InstallError>(())
            })
            .unwrap();
    }
    #[test]
    fn restored_rows_keep_their_waiting_reason_or_run_again() {
        let request = InstallQueueRequest::Vanilla {
            version_id: "1.21.4".into(),
        };
        for waiting in Waiting::ALL {
            let status = Status {
                phase: Phase::Queued(waiting),
                ..Status::queued(OperationId::new())
            };
            let encoded = serde_json::to_string(&status.view("id", &request)).unwrap();
            let queued = Status::restore(&encoded, "queued", false).unwrap();
            assert_eq!(queued.view("id", &request), status.view("id", &request));
            let interrupted = Status::restore(&encoded, "running", false).unwrap();
            assert!(matches!(
                interrupted.phase,
                Phase::Queued(Waiting::Restarted)
            ));
            let content = Status::restore(&encoded, "running", true).unwrap();
            assert!(content.phase.is_settlement());
        }
    }
    #[test]
    fn terminal_status_is_separate_from_leaf_publication_progress() {
        for (phase, label, current, total, percent) in [
            ("client_jar", "Downloading Minecraft", 0, 1, 0),
            ("java_runtime", "Preparing Java", 3, 10, 30),
            ("libraries", "Downloading libraries", 10, 10, 99),
            ("game_publish", "Finalizing game files", 0, 1, 0),
            ("game_publish", "Finalizing game files", 1, 1, 99),
        ] {
            let event = DownloadProgress {
                phase: phase.into(),
                current,
                total,
                file: Some("private/path".into()),
                error: None,
                done: false,
                bytes_done: None,
                bytes_total: None,
            };
            assert_eq!(
                serde_json::to_value(Phase::Running(event).view()).unwrap(),
                serde_json::json!({
                    "phase_id": phase, "label": label, "progress_pct": percent,
                    "terminal": false, "failed": false,
                    "active_step": {
                        "phase_id": phase, "label": label, "progress_pct": percent,
                        "current": current, "total": total
                    }
                })
            );
        }
    }
}
