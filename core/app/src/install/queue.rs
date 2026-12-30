//! Every installation, one at a time. The queue is stored: after a restart an
//! interrupted installation runs again and skips each file that is already right.

pub use super::artifacts::InstalledVersionReceipt;
use super::{
    artifacts::{ActivatedVersion, InventoryRetention},
    model::*,
};
use crate::{
    content::{
        catalog::ContentService,
        install::{ContentMutations, MutationError},
        model::{CanonicalId, ContentKind},
    },
    instances::{
        game::Game,
        model::{InstanceError, InstanceId},
        setup::{
            SetupWork, has_pending as has_pending_setup, is_going_on as is_being_set_up,
            mark as mark_setup,
        },
    },
    library::{GenerationPin, LibraryLifecycle},
    public::{OperationId, Tone},
    storage::{
        MetadataStore, Migration, StorageError,
        rusqlite::{self, OptionalExtension, params},
    },
    tasks::{ArtifactKey, CancellationToken, ExclusionLease, Exclusions, TaskHandle, TaskOwner},
    telemetry::{Telemetry, TelemetryErrorKind, TelemetryEvent},
};
use axial_fs::FileTrouble;
#[cfg(feature = "test-support")]
pub use axial_minecraft::download::InstallTestEndpoints;
use axial_minecraft::fetch::FetchError;
use axial_minecraft::files::{GameFolder, require_space};
use axial_minecraft::loaders::{LoaderBuildRecord, LoaderError};
use axial_minecraft::{
    DownloadError, DownloadProgress, Downloader, InstalledFiles, LoaderComponentId,
    ManagedRuntimeCache, Progress,
};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkAdmission, PhysicalWorkOwner, PhysicalWorkRequest,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

/// Failures retained for display until dismissed or superseded.
const RETAINED_FAILURES: usize = 8;
/// More mods than any instance has, and few enough for one request.
const MAX_CHANGED_CONTENT: usize = 2048;
const INSPECTION: PhysicalWorkRequest = PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0);

pub const MIGRATION: Migration = Migration {
    id: "install.v1",
    sql: "
CREATE TABLE install_queue (
 id TEXT PRIMARY KEY, request_json TEXT NOT NULL, target_json TEXT NOT NULL,
 accepted_at INTEGER NOT NULL, is_started INTEGER NOT NULL
);
CREATE TABLE installed_versions (
 version_id TEXT PRIMARY KEY, inventory_json TEXT NOT NULL,
 is_ready INTEGER NOT NULL,
 quick_play INTEGER NOT NULL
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
    #[error(
        "Axial can't open its own folder. Check that its disk is connected, then restart Axial."
    )]
    LibraryUnavailable,
    #[error("Axial is still busy with another change. Wait until it is done.")]
    Busy,
    #[error("Axial couldn't save the installation. Restart Axial and try again.")]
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
        "The instance can't be changed right now. Wait for the game or the current change to finish."
    )]
    InstanceInUse,
    #[error(
        "Content changed or conflicts with existing files. Review the selection and try again."
    )]
    ContentConflict,
    #[error("Other installed content still needs this. Remove it too, or keep this installed.")]
    ContentRequired,
    #[error("This would stop the game from loading, so nothing was changed.")]
    ContentIncompatible,
    #[error("The mod loader for this isn't installed, so nothing was changed. Try again.")]
    LoaderMissing,
    #[error("No mod loader runs this on the Minecraft version of the instance.")]
    NoLoaderFits,
    #[error("Some updates don't fit with your other mods yet. Everything else is updated.")]
    UpdatesWait,
    #[error("A downloaded file did not match its published checksum. Try again later.")]
    ContentIntegrity,
    #[error("This content is larger than Axial can install safely.")]
    ContentTooLarge,
    #[error("The content provider returned files Axial cannot install.")]
    ContentInvalid,
    #[error(
        "Axial was closed before this was done. Nothing was changed, so you can just try again."
    )]
    ContentInterrupted,
    #[error("An earlier installation isn't finished. Restart Axial to finish it.")]
    SettlementRequired,
    #[error("Installations are unavailable while the application is shutting down.")]
    Closed,
    #[error("Installation resolution was cancelled.")]
    Cancelled,
    #[error("No Java runtime for this version is published for this computer.")]
    RuntimeUnavailable,
    #[error("Loader preparation failed before installation could finish.")]
    LoaderProcessor,
    #[error(transparent)]
    Files(FileTrouble),
    #[error("The installation was interrupted. Try again.")]
    Interrupted,
    #[error("The installation failed. Check your connection and try again.")]
    Failed,
}

/// What the player reads about a failed installation. The error's own text can hold paths and
/// addresses, so it stays here.
impl From<&LoaderError> for InstallError {
    fn from(error: &LoaderError) -> Self {
        match error {
            LoaderError::BuildNotFound(_) => Self::LoaderUnavailable,
            LoaderError::ProcessorFailed(_) => Self::LoaderProcessor,
            LoaderError::Download(DownloadError::JavaUnavailable { .. }) => {
                Self::RuntimeUnavailable
            }
            LoaderError::Download(DownloadError::File(error)) | LoaderError::Io(error) => {
                Self::Files(error.into())
            }
            _ => Self::Failed,
        }
    }
}
impl From<StorageError> for InstallError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Sqlite(_) => Self::Files(error.trouble()),
            _ => Self::Storage,
        }
    }
}
impl From<rusqlite::Error> for InstallError {
    fn from(error: rusqlite::Error) -> Self {
        StorageError::from(error).into()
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
    scheduling: AtomicBool,
    natives: super::vanilla::NativeRetention,
    inventories: InventoryRetention,
}
struct State {
    /// Ends the download that runs while the player still chooses.
    preparing: CancellationToken,
    epoch: String,
    registry_revision: u64,
    revision: u64,
    queued: VecDeque<String>,
    active: Option<String>,
    entries: BTreeMap<String, Entry>,
    failures: VecDeque<InstallQueueFailureViewModel>,
}
struct Entry {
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
            Self::SettlementRequired => plain(
                "settlement_required",
                "This installation isn't finished yet",
            ),
            Self::Running(event) => {
                let label = match event.phase.as_str() {
                    "version_json" => "Preparing Minecraft",
                    "client_jar" => "Downloading Minecraft",
                    "libraries" => "Downloading libraries",
                    "asset_index" | "assets" => "Downloading assets",
                    "java_runtime" => "Preparing Java",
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
    fn new(phase: Phase) -> Self {
        Self {
            revision: 1,
            operation_id: OperationId::new(),
            phase,
            progress: Vec::new(),
        }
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
            preparing: CancellationToken::new(),
            epoch: uuid::Uuid::new_v4().to_string(),
            registry_revision: 0,
            revision: 1,
            queued: VecDeque::new(),
            active: None,
            entries: BTreeMap::new(),
            failures: VecDeque::new(),
        };
        let pending: Vec<(String, String, String, bool)> = storage.read(|db| {
            let mut statement = db.prepare(
                "SELECT id, request_json, target_json, is_started FROM install_queue
                 ORDER BY is_started DESC, accepted_at, rowid",
            )?;
            statement
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<Vec<_>, _>>()
                .map_err(InstallError::from)
        })?;
        let pin = library.admit().ok();
        for (id, request, item, is_started) in pending {
            let item = serde_json::from_str::<InstallItem>(&item).ok();
            let request = serde_json::from_str::<InstallQueueRequest>(&request).ok();
            let (Some(item), Some(request)) = (&item, request) else {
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
            // An interrupted change of the content is settled from its own journal first. All
            // else runs again, also the setup of a new instance.
            let settles = matches!(&request, InstallQueueRequest::Content { instance_id, .. }
                if is_started && settles_first(&storage, instance_id));
            let status = if settles {
                state.active = Some(id.clone());
                Status::new(Phase::SettlementRequired)
            } else {
                state.queued.push_back(id.clone());
                Status::new(Phase::Queued(Waiting::Restarted))
            };
            state.entries.insert(
                id,
                Entry {
                    request,
                    item,
                    status,
                    pin: pin.clone(),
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
                scheduling: AtomicBool::new(false),
                natives: super::vanilla::NativeRetention::default(),
                inventories: InventoryRetention::default(),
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

    /// Downloads what a version needs while the player still chooses, and leaves it to the
    /// installation. Ends when the queue or a game has something to do.
    pub async fn prepare_downloads(&self, version: String) -> Result<(), InstallError> {
        axial_minecraft::portable_path::PortableFileName::new_exact(&version)
            .map_err(|_| InstallError::InvalidRequest)?;
        let mut activity = self.work.subscribe_activity();
        let mut tasks = self.inner.owner.subscribe();
        let preparing = {
            let mut state = self.inner.state.lock().expect("install queue lock");
            if self.inner.owner.is_closing() || state.active.is_some() || !state.queued.is_empty() {
                return Ok(());
            }
            state.preparing.cancel();
            state.preparing = CancellationToken::new();
            state.preparing.clone()
        };
        let pin = self
            .inner
            .library
            .admit()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let prepare = async {
            let folder = self.game_folder(&pin, &version).await?;
            if folder.is_repair || self.work.activity().count > 0 {
                return Ok(());
            }
            let prepared = self.downloader(folder.files).prepare(&version).await;
            match prepared.map_err(|error| InstallError::from(&error.into())) {
                Err(full @ InstallError::Files(FileTrouble::DiskFull)) => Err(full),
                // The installation tries again and says what is wrong.
                _ => Ok(()),
            }
        };
        tokio::select! {
            biased;
            () = preparing.cancelled() => Ok(()),
            _ = tasks.wait_for(|()| self.inner.owner.is_closing()) => Ok(()),
            _ = activity.changed() => Ok(()),
            result = prepare => result,
        }
    }

    /// Where the files of this library go. Those of installed versions are known.
    async fn game_folder(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<InstallFolder, InstallError> {
        let versions: Vec<String> = self.inner.storage.read(|db| {
            let mut statement = db.prepare("SELECT inventory_json FROM installed_versions")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok::<_, InstallError>(rows.collect::<Result<_, _>>()?)
        })?;
        let versions = versions
            .iter()
            .filter_map(|version| serde_json::from_str::<ActivatedVersion>(version).ok())
            .collect::<Vec<_>>();
        let is_repair = versions.iter().any(|it| it.version_id == version_id);
        let known = versions.into_iter().flat_map(|version| version.files);
        let root = pin
            .read_projection()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        Ok(InstallFolder {
            files: GameFolder::open(root, known, is_repair).await,
            is_repair,
        })
    }

    fn downloader(&self, folder: GameFolder) -> Downloader {
        let downloader = Downloader::new(folder, self.inner.runtime.clone());
        #[cfg(feature = "test-support")]
        if let Some(endpoints) = &self.test_endpoints {
            return downloader.with_test_endpoints(endpoints.clone());
        }
        downloader
    }

    /// Removes what downloads left that nobody goes on with.
    pub async fn clear_parts(&self) {
        let is_wanted = {
            let state = self.inner.state.lock().expect("install queue lock");
            self.inner.owner.is_closing() || state.active.is_some() || !state.queued.is_empty()
        };
        let Some(root) = (!is_wanted)
            .then(|| self.inner.library.admit().ok()?.read_projection().ok())
            .flatten()
        else {
            return;
        };
        let library = GameFolder::open(root, [], false).await.clear_parts().await;
        let java = self.inner.runtime.clear_parts().await;
        if let Err(error) = library.and(java) {
            tracing::debug!(?error, "Unfinished downloads could not be removed");
        }
    }

    fn check_space(&self, pin: &GenerationPin) -> Result<(), InstallError> {
        let library = pin
            .read_projection()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        [library.as_path(), self.inner.runtime.root()]
            .into_iter()
            .try_for_each(|folder| require_space(folder, 0))
            .map_err(|error| InstallError::Files(error.into()))
    }

    /// What the end of the process does to a queue.
    #[cfg(test)]
    pub(crate) fn end(&self) {
        let mut state = self.inner.state.lock().unwrap();
        state.queued.clear();
        state.active = None;
        state.entries.clear();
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
    /// The game that something in the queue gives this instance.
    pub(crate) fn coming_game(&self, id: &InstanceId) -> Option<Game> {
        let state = self.inner.state.lock().expect("install queue lock");
        let entries = (state.active.iter().chain(&state.queued))
            .filter_map(|entry| state.entries.get(entry))
            .filter(|entry| !entry.status.phase.is_finished());
        entries.into_iter().find_map(|entry| match &entry.request {
            InstallQueueRequest::Content {
                instance_id,
                new_game: Some(game),
                ..
            } if instance_id == id.as_str() => Some(Game::named(game)),
            _ => None,
        })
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
    pub fn status(&self, id: &str) -> Result<InstallStatusResponse, InstallError> {
        let state = self.inner.state.lock().expect("install queue lock");
        let entry = state.entries.get(id).ok_or(InstallError::NotFound)?;
        Ok(entry.view(id))
    }

    async fn resolve_loader_record(
        &self,
        component: LoaderComponentId,
        build: &str,
    ) -> Result<LoaderBuildRecord, InstallError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(url) = self.test_builds(build) {
            let build = axial_minecraft::loaders::resolve_fabric_build_for_test(build, &url).await;
            return build.map_err(|_| InstallError::LoaderUnavailable);
        }
        axial_minecraft::loaders::resolve_build(component, build)
            .await
            .map_err(|error| (&error).into())
    }

    #[cfg(any(test, feature = "test-support"))]
    fn test_builds(&self, build: &str) -> Option<String> {
        #[cfg(test)]
        if let Some(url) = &self.loader_url {
            return Some(url.to_string());
        }
        #[cfg(feature = "test-support")]
        if let Some(endpoints) = &self.test_endpoints {
            let (_, minecraft_version, _) = axial_minecraft::loaders::parse_build_id(build)?;
            return Some(endpoints.fabric_builds(&minecraft_version).into());
        }
        let _ = build;
        None
    }

    /// Asks the server of the loader, so a caller can give up while it waits.
    pub async fn resolve_target(
        &self,
        request: &InstallQueueRequest,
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
                let record = self.resolve_loader_record(*component_id, build_id).await?;
                Ok(item_for_loader(&record))
            }
            InstallQueueRequest::Content {
                instance_id,
                label,
                action,
                new_game,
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
                let own = Game::of(&record.instance);
                let game = new_game.as_deref().map_or_else(|| own.clone(), Game::named);
                if !own.can_become(&game) {
                    return Err(InstallError::ContentConflict);
                }
                Ok(InstallItem {
                    version_id: game.version_id,
                    loader: None,
                    content: Some(InstallContentItem {
                        instance_id: instance_id.clone(),
                        label: label.clone(),
                        action: action.clone(),
                        new_game: new_game.as_deref().map(Game::named),
                    }),
                })
            }
        }
    }

    pub async fn enqueue(
        &self,
        request: InstallQueueRequest,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        self.enqueue_with_placement(request, false).await
    }

    pub async fn retry(
        &self,
        request: InstallQueueRequest,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let response = self.enqueue_with_placement(request, true).await?;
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

    /// Ends the setup of this instance if it still waits without its work, so that it does not
    /// hold up the others.
    pub(crate) fn end_detached_setup(&self, id: &InstanceId) {
        let waiting = {
            let state = self.inner.state.lock().expect("install queue lock");
            if self.inner.owner.is_closing() {
                return;
            }
            // Its setup comes first. What the player added since waits behind it.
            let mut entries = (state.active.iter().chain(&state.queued))
                .filter_map(|entry| Some((entry, state.entries.get(entry)?)));
            entries
                .find(|(_, entry)| {
                    matches!(&entry.request, InstallQueueRequest::Content { instance_id, .. }
                        if instance_id == id.as_str())
                })
                .filter(|(_, entry)| entry.setup.is_none())
                .map(|(entry, _)| entry.clone())
        };
        if let Some(entry) = waiting {
            let stopped = self
                .inner
                .storage
                .transaction(|db| mark_setup(db, id.as_str(), true).map_err(InstallError::from));
            if stopped.is_err() {
                tracing::warn!("The next start tries this setup again.");
            }
            let error = Some(InstallError::Interrupted);
            self.complete(&entry, InstallOutcome::Failed, error, None);
            self.resume_queued();
        }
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
        let pin = work.instance().generation().clone();
        let version_id = &work.instance().record().instance.version_id;
        let first = self.missing_version(&pin, version_id, prerequisite).await?;
        let item = self.resolve_target(&request).await?;
        let response = self.enqueue_resolved(first, request, item, pin, Some(work), front);
        self.resume_queued();
        self.settle_started(response?).await
    }

    /// What installs this version first, if it isn't ready.
    async fn missing_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        request: InstallQueueRequest,
    ) -> Result<Option<(InstallQueueRequest, InstallItem)>, InstallError> {
        if self.has_ready_version(pin, version_id).await? {
            return Ok(None);
        }
        let item = self.resolve_target(&request).await?;
        Ok(Some((request, item)))
    }

    async fn enqueue_with_placement(
        &self,
        request: InstallQueueRequest,
        front: bool,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let item = self.resolve_target(&request).await?;
        let pin = self.inner.library.admit();
        let pin = pin.map_err(|_| InstallError::LibraryUnavailable)?;
        let first = match &request {
            InstallQueueRequest::Content {
                new_game: Some(game),
                ..
            } => {
                let install = Game::named(game).install_request();
                self.missing_version(&pin, game, install).await?
            }
            _ => None,
        };
        let result = self.enqueue_resolved(first, request, item, pin, None, front);
        self.resume_queued();
        result
    }

    /// `first` is the version that the content needs. It goes right before it.
    fn enqueue_resolved(
        &self,
        first: Option<(InstallQueueRequest, InstallItem)>,
        request: InstallQueueRequest,
        item: InstallItem,
        pin: GenerationPin,
        setup: Option<SetupWork>,
        front: bool,
    ) -> Result<InstallQueueStateResponse, InstallError> {
        let mut state = self.inner.state.lock().expect("install queue lock");
        let is_queued = (state.entries.values())
            .any(|entry| !entry.status.phase.is_finished() && entry.request == request);
        let result = if front {
            self.admit_locked(&mut state, request, item, pin.clone(), setup, true)
                .and_then(|id| {
                    if let Some((first, item)) = first {
                        self.admit_locked(&mut state, first, item, pin, None, true)?;
                    }
                    Ok(id)
                })
        } else {
            let first = first.map_or(Ok(()), |(first, item)| {
                self.admit_locked(&mut state, first, item, pin.clone(), None, is_queued)
                    .map(drop)
            });
            first.and_then(|()| self.admit_locked(&mut state, request, item, pin, setup, false))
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
        if let InstallQueueRequest::Content { instance_id, .. } = &request {
            let (_, mutations) = self
                .content
                .as_ref()
                .ok_or(InstallError::ContentUnavailable)?;
            mutations
                .directories()
                .registry()
                .get_live(
                    &instance_id
                        .parse()
                        .map_err(|_| InstallError::InvalidRequest)?,
                )
                .map_err(|_| InstallError::NotFound)?;
        }
        let id = uuid::Uuid::new_v4().to_string();
        if self.inner.owner.is_closing() {
            return Err(InstallError::Closed);
        }
        if let Some(existing_id) = state
            .entries
            .iter()
            .find(|(_, entry)| !entry.status.phase.is_finished() && entry.request == request)
            .map(|(id, _)| id.clone())
        {
            let existing = state.entries.get(&existing_id).expect("existing install");
            // The instance of a content change can have got another game since.
            if (existing.item != item && item.content.is_none()) || existing.pin.is_none() {
                return Err(InstallError::LibraryUnavailable);
            }
            if front && state.queued.iter().any(|id| id == &existing_id) {
                self.inner.storage.transaction(|db| {
                    db.execute("UPDATE install_queue SET accepted_at=(SELECT MIN(accepted_at)-1 FROM install_queue) WHERE id=?1", [&existing_id])?;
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
        let request_json = serde_json::to_string(&request).map_err(|_| InstallError::Storage)?;
        let item_json = serde_json::to_string(&item).map_err(|_| InstallError::Storage)?;
        self.inner.storage.transaction(|db| {
            let accepted_at = if front {
                db.query_row("SELECT COALESCE(MIN(accepted_at)-1,?1) FROM install_queue", [now_ms() as i64], |row| row.get::<_, i64>(0))?
            } else { now_ms() as i64 };
            db.execute("INSERT INTO install_queue(id,request_json,target_json,accepted_at,is_started) VALUES(?1,?2,?3,?4,0)",
                params![id, request_json, item_json, accepted_at])?;
            if let Some(setup) = &setup {
                mark_setup(db, setup.instance().record().instance.id.as_str(), false)?;
            }
            Ok::<_, InstallError>(())
        })?;
        if front {
            state.queued.push_front(id.clone());
        } else {
            state.queued.push_back(id.clone());
        }
        state.preparing.cancel();
        state.entries.insert(
            id.clone(),
            Entry {
                request,
                item,
                status: Status::new(Phase::Queued(Waiting::Accepted)),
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
        let queue = self.clone();
        let id = id.to_owned();
        self.inner
            .owner
            .try_spawn(work.clone(), move |_| async move {
                queue.remove_queued(&id)?;
                let result = work.remove().await;
                let mut state = queue.inner.state.lock().expect("install queue lock");
                state.registry_revision = state.registry_revision.saturating_add(1);
                publish(&queue.inner, &mut state);
                let mut response = project(&state);
                match result {
                    Ok(removed) => response.removed_instance_id = removed.map(|id| id.to_string()),
                    Err(error) => {
                        response.notice = Some(InstallQueueNoticeViewModel {
                            state_id: "instance_stays".into(),
                            tone: Tone::Warn,
                            message: "Removed from queue. Its instance is still there.".into(),
                            detail: Some(error.to_string()),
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
        end_row(&self.inner.storage, id, entry.setup.as_ref())?;
        entry.status = status;
        entry.pin = None;
        entry.setup = None;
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
        let mut released = self.inner.exclusions.released();
        self.start_next();
        let needs_scheduler = {
            let state = self.inner.state.lock().expect("install queue lock");
            state.active.is_none() && !state.queued.is_empty()
        };
        if !needs_scheduler || self.inner.scheduling.swap(true, Ordering::AcqRel) {
            return;
        }
        let queue = self.clone();
        let mut queue_changes = self.inner.latest.subscribe();
        tokio::spawn(async move {
            loop {
                {
                    let state = queue.inner.state.lock().expect("install queue lock");
                    if queue.inner.owner.is_closing()
                        || state.active.is_some()
                        || state.queued.is_empty()
                    {
                        break;
                    }
                }
                tokio::select! {
                    change = changes.changed() => if change.is_err() { break; },
                    change = queue_changes.changed() => if change.is_err() { break; },
                    _ = released.recv() => {}
                }
                queue.start_next();
            }
            queue.inner.scheduling.store(false, Ordering::Release);
        });
    }

    /// The versions that are ready to play, and whether they know Quick Play. This says what the
    /// last check found. Play looks at the files.
    pub(crate) fn ready_versions(&self) -> Result<BTreeMap<String, bool>, InstallError> {
        self.inner.storage.read(|db| {
            let mut statement =
                db.prepare("SELECT version_id,quick_play FROM installed_versions WHERE is_ready")?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The files of an installed version if they are right. Other work can hold every worker
    /// for a moment, and neither Play nor the page fails for that.
    pub async fn ready_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        self.inspect_version(pin, version_id, INSPECTION).await
    }

    /// The same for what Axial does by itself. It leaves the other workers to the player.
    pub(crate) async fn ready_version_ahead(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        let request = PhysicalWorkRequest::background(PhysicalIoClass::Read, 0);
        self.inspect_version(pin, version_id, request).await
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

    /// Only while nothing else needs the disk.
    pub(crate) async fn warm_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
    ) -> Option<InstalledVersionReceipt> {
        let worker = self.work.try_admit_idle_read().ok()?;
        self.inspect_with(pin, version_id, worker).await.ok()
    }

    async fn inspect_version(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        request: PhysicalWorkRequest,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        let worker = self.work.admit(request).await;
        let worker = worker.map_err(|_| InstallError::AtCapacity)?;
        self.inspect_with(pin, version_id, worker).await
    }

    async fn inspect_with(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        worker: PhysicalWorkAdmission,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        let (queue, pin, version_id) = (self.clone(), pin.clone(), version_id.to_owned());
        worker
            .run_parallel(move |_, workers| queue.check_files(&pin, &version_id, &workers))
            .await
            .map_err(|_| InstallError::NotReady)?
    }

    /// Compares the files with what is recorded about them. Only a file that is really missing or
    /// different takes "ready" back, and the next check that finds all of them gives it again.
    fn check_files(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        workers: &axial_resource::PhysicalWorkParallelism,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        let inventories = &self.inner.inventories;
        if let Some(receipt) = inventories.reuse(pin, version_id, workers) {
            return Ok(receipt);
        }
        let storage = &self.inner.storage;
        let (record, was_ready) = storage
            .read(|db| {
                db.query_row(
                    "SELECT inventory_json,is_ready FROM installed_versions
                     WHERE version_id=?1",
                    [version_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(InstallError::from)
            })?
            .ok_or(InstallError::NotReady)?;
        let checked = serde_json::from_str::<ActivatedVersion>(&record)
            .map_err(|_| InstallError::NotReady)
            .and_then(|version| version.inspect(pin.clone(), workers));
        // Without its disk every file looks missing.
        pin.revalidate()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let is_ready = match &checked {
            Ok(_) => true,
            Err(InstallError::Files(_) | InstallError::LibraryUnavailable) => was_ready,
            Err(_) => false,
        };
        let stored = match &checked {
            Ok((receipt, has_news)) if *has_news || !was_ready => {
                update_version(storage, receipt.files(), Some(&record))
            }
            Err(_) if was_ready && !is_ready => storage.transaction(|db| {
                db.execute(
                    "UPDATE installed_versions SET is_ready=0
                     WHERE version_id=?1 AND inventory_json=?2",
                    params![version_id, record],
                )?;
                Ok(())
            }),
            _ => Ok(()),
        };
        if let Err(error) = stored {
            // The next check compares the same files again.
            tracing::debug!(?error, "What the disk says could not be stored");
        }
        if is_ready != was_ready {
            self.invalidate_registry();
        }
        let (receipt, _) = checked?;
        inventories.insert(&receipt);
        Ok(receipt)
    }

    fn start_next(&self) {
        let mut state = self.inner.state.lock().expect("install queue lock");
        if state.active.is_some() || self.inner.owner.is_closing() {
            return;
        }
        let Some(id) = state.queued.front().cloned() else {
            return;
        };
        let entry = state.entries.get_mut(&id).expect("queued install exists");
        // A change of the content has its instance to itself, from the start to the end.
        let mut target = None;
        if let InstallQueueRequest::Content { instance_id, .. } = &entry.request {
            if self.content.is_none() {
                return;
            }
            let Ok(instance) = instance_id.parse::<InstanceId>() else {
                return;
            };
            if entry.setup.is_none() {
                if is_being_set_up(&self.inner.storage, &instance).unwrap_or(true) {
                    return;
                }
                // Others are done after a moment, but a game can go on for hours. So the
                // change starts beside it and tells the player to wait for the game.
                let is_playing = self.inner.exclusions.is_playing(instance_id);
                target = (!is_playing).then(|| instance_id.clone());
            }
        }
        let Some(pin) = entry.pin.clone() else {
            return;
        };
        let Ok(lease) = self.inner.exclusions.try_acquire(
            target,
            install_artifacts(&entry.request, &pin.library_id().to_string()),
        ) else {
            return;
        };
        let request = entry.request.clone();
        let cancel = entry.cancel.clone();
        let setup = entry.setup.clone();
        let started = self.inner.storage.transaction(|db| {
            db.execute("UPDATE install_queue SET is_started=1 WHERE id=?1", [&id])
                .map(drop)
                .map_err(InstallError::from)
        });
        if started.is_err() {
            return;
        }
        entry.status.phase = Phase::Starting;
        entry.started_at = Some(now_ms());
        state.active = Some(id.clone());
        state.queued.pop_front();
        let queue = self.clone();
        let worker_id = id.clone();
        // A change of the content guards the instance itself, and has released it by the time
        // that it counts as done.
        let shared =
            (!matches!(request, InstallQueueRequest::Content { .. })).then(|| lease.clone());
        let retained = (pin.clone(), shared, setup);
        let result = self
            .inner
            .owner
            .try_spawn(retained, move |owner_cancel| async move {
                let result = queue
                    .run(&worker_id, &pin, lease, request, cancel, owner_cancel)
                    .await;
                queue.finish(&worker_id, result);
            });
        if let Ok(handle) = result {
            let queue = self.clone();
            // The next one starts after this one has fully ended.
            tokio::spawn(async move { queue.join_worker(&id, handle).await });
        } else {
            let entry = state.entries.get_mut(&id).expect("install exists");
            entry.status.phase = Phase::Queued(Waiting::Slot);
            entry.started_at = None;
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
        self.clear_parts().await;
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
        lease: ExclusionLease,
        request: InstallQueueRequest,
        cancel: CancellationToken,
        owner_cancel: CancellationToken,
    ) -> Result<InstallOutcome, WorkFailure> {
        if cancel.is_cancelled() || owner_cancel.is_cancelled() {
            return Ok(InstallOutcome::Cancelled);
        }
        let version_id = {
            let state = self.inner.state.lock().expect("install queue lock");
            let entry = state.entries.get(id).ok_or(InstallError::NotFound)?;
            entry.item.version_id.clone()
        };
        let is_content = matches!(request, InstallQueueRequest::Content { .. });
        // Its files can be right after all, for example when somebody put them back.
        if !is_content && self.ready_version(pin, &version_id).await.is_ok() {
            return Ok(InstallOutcome::Succeeded);
        }
        let progress = self.progress_of(id);
        let first = if is_content {
            "content_planning"
        } else {
            "version_json"
        };
        progress.step(first, 0, 1);
        self.check_space(pin)?;
        if let InstallQueueRequest::Content {
            instance_id,
            action,
            ..
        } = request
        {
            return self
                .run_content(id, pin, lease, &instance_id, action, &owner_cancel)
                .await;
        }
        let install = async {
            let folder = self.game_folder(pin, &version_id).await?.files;
            let downloader = self.downloader(folder.clone());
            let installed = match request {
                InstallQueueRequest::Loader {
                    component_id,
                    build_id,
                } => {
                    let record = self.resolve_loader_record(component_id, &build_id).await?;
                    let installed = downloader.install_loader(&record, &progress).await;
                    installed.map(|installed| vec![installed.base, installed.loader])
                }
                _ => {
                    let installed = downloader.install(&version_id, &progress).await;
                    installed
                        .map(|(_, installed)| vec![installed])
                        .map_err(LoaderError::from)
                }
            };
            let installed = installed.map_err(|error| failed(id, &error))?;
            // A record says that its files are there, so they reach the disk before it.
            let flushed = folder.flush().await.map_err(LoaderError::from);
            flushed.map_err(|error| failed(id, &error))?;
            Ok::<_, InstallError>(installed)
        };
        let Some(installed) = cancel.run(owner_cancel.run(install)).await.flatten() else {
            return Ok(InstallOutcome::Cancelled);
        };
        for installed in installed? {
            self.record_version(pin, installed).await?;
        }
        Ok(InstallOutcome::Succeeded)
    }

    async fn run_content(
        &self,
        id: &str,
        pin: &GenerationPin,
        lease: ExclusionLease,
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
        let (setup, new_game) = {
            let state = self.inner.state.lock().expect("install queue lock");
            let entry = state
                .entries
                .get(id)
                .ok_or(WorkFailure::Failed(InstallError::NotFound))?;
            let content = entry.item.content.as_ref();
            let new_game = content.and_then(|content| content.new_game.clone());
            (entry.setup.clone(), new_game)
        };
        if let Some(work) = setup {
            return self.run_setup(id, &work, cancel).await;
        }
        let record = mutations
            .directories()
            .registry()
            .get_live(&instance_id)
            .map_err(|_| WorkFailure::Failed(InstallError::NotFound))?;
        let mut mutations = mutations
            .as_ref()
            .clone()
            .with_progress(self.progress_of(id))
            .with_completion(self.completion(id));
        let own = Game::of(&record.instance);
        if let Some(game) = new_game.filter(|game| *game != own) {
            if !own.can_become(&game) {
                return Err(WorkFailure::Failed(InstallError::ContentConflict));
            }
            // It came right before this. Without it the instance stays as it is.
            if self.ready_version(pin, &game.version_id).await.is_err() {
                return Err(WorkFailure::Failed(InstallError::LoaderMissing));
            }
            mutations = mutations.with_game(game);
        }
        let service = service.with_cancellation(cancel.clone());
        let mut waiting = None;
        let result: Result<(), MutationError> = async {
            let admitted = mutations
                .directories()
                .admit_taken(&instance_id, pin.clone(), lease)
                .map_err(|_| MutationError::Unavailable)?;
            let task = match action {
                InstallQueueContentActionRequest::Install {
                    selections,
                    allow_incompatible,
                    replace_files,
                } => {
                    waiting = mutations
                        .install_chosen(
                            &service,
                            &admitted,
                            selections,
                            allow_incompatible,
                            &replace_files,
                        )
                        .await?;
                    return Ok(());
                }
                InstallQueueContentActionRequest::Uninstall { canonical_ids } => mutations.remove(
                    admitted,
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
                        mutations.install_pack(&service, admitted, pack, include_overrides)?
                    } else {
                        mutations
                            .install_selected_pack(
                                &service,
                                admitted,
                                &canonical_id,
                                &version_id,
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
        match self.content_outcome(&instance_id, result, cancel) {
            Ok(InstallOutcome::Succeeded) if waiting.is_some() => {
                Err(WorkFailure::Partly(waiting.unwrap_or_default()))
            }
            outcome => outcome,
        }
    }

    /// A new instance belongs to its setup until its content is there.
    async fn run_setup(
        &self,
        id: &str,
        work: &SetupWork,
        cancel: &CancellationToken,
    ) -> Result<InstallOutcome, WorkFailure> {
        let instance = &work.instance().record().instance;
        self.ready_version(work.instance().generation(), &instance.version_id)
            .await
            .map_err(WorkFailure::Failed)?;
        let result = work
            .execute(cancel, self.progress_of(id), self.completion(id))
            .await;
        self.content_outcome(&instance.id, result.map_err(setup_failure), cancel)
    }

    fn progress_of(&self, id: &str) -> Progress {
        let (queue, id) = (self.clone(), id.to_owned());
        Progress::new(move |event| queue.progress(&id, event))
    }

    /// Saves the success of a content change together with the change itself.
    /// The work leaves the queue in the transaction that ends its change.
    fn completion(&self, id: &str) -> crate::content::install::Completion {
        let id = id.to_owned();
        Arc::new(move |tx| {
            tx.execute("DELETE FROM install_queue WHERE id=?1", [&id])
                .map(drop)
        })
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
            Err(MutationError::Incompatible(refused)) => Err(WorkFailure::Explained(
                InstallError::ContentIncompatible,
                crate::content::install::reasons(&refused),
            )),
            Err(error) => Err(WorkFailure::Failed(content_failure(&error))),
        }
    }

    fn finish(&self, id: &str, result: Result<InstallOutcome, WorkFailure>) {
        if self.was_cut_off(id, &result) {
            return;
        }
        let (outcome, error, detail) = match result {
            Ok(outcome) => (outcome, None, None),
            Err(WorkFailure::Failed(InstallError::Cancelled)) => {
                (InstallOutcome::Cancelled, None, None)
            }
            Err(WorkFailure::Failed(error)) => (InstallOutcome::Failed, Some(error), None),
            Err(WorkFailure::Explained(error, detail)) => {
                (InstallOutcome::Failed, Some(error), Some(detail))
            }
            Err(WorkFailure::Partly(detail)) => (
                InstallOutcome::Succeeded,
                Some(InstallError::UpdatesWait),
                Some(detail),
            ),
            Err(WorkFailure::Unsettled) => return self.require_settlement(id),
        };
        self.complete(id, outcome, error, detail);
    }

    /// Closing Axial ended it. The next start goes on with it, as after a power cut.
    fn was_cut_off(&self, id: &str, result: &Result<InstallOutcome, WorkFailure>) -> bool {
        let state = self.inner.state.lock().expect("install queue lock");
        self.inner.owner.is_closing()
            && !matches!(result, Ok(InstallOutcome::Succeeded))
            && (state.entries.get(id)).is_some_and(|entry| !entry.cancel.is_cancelled())
    }

    /// Settles an interrupted content change from its journal, then ends its request.
    async fn recover_content(&self, id: &str) -> Result<(), InstallError> {
        let (_, mutations) = self
            .content
            .as_ref()
            .ok_or(InstallError::ContentUnavailable)?;
        let (pin, setup, instance_id) = {
            let state = self.inner.state.lock().expect("install queue lock");
            let entry = state.entries.get(id).ok_or(InstallError::NotFound)?;
            let InstallQueueRequest::Content { instance_id, .. } = entry.request.clone() else {
                return Err(InstallError::InvalidRequest);
            };
            let pin = entry.pin.clone().ok_or(InstallError::LibraryUnavailable)?;
            (pin, entry.setup.clone(), instance_id)
        };
        let instance: InstanceId = instance_id
            .parse()
            .map_err(|_| InstallError::InvalidRequest)?;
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
        let mut mutations = mutations
            .as_ref()
            .clone()
            .with_progress(self.progress_of(id));
        let queue = self.clone();
        let worker_id = id.to_owned();
        let joined = (|| -> Result<_, InstallError> {
            if setup.is_none() {
                mutations = mutations.with_completion(self.completion(id));
            }
            let task = self
                .inner
                .owner
                .try_spawn((pin, setup.clone()), move |cancel| async move {
                    let pending =
                        crate::content::install::has_pending(&queue.inner.storage, &instance)
                            .unwrap_or(true);
                    let ended = if pending {
                        match mutations.resume(&instance) {
                            Ok(task) => task
                                .join()
                                .await
                                .unwrap_or(Err(MutationError::Pending))
                                .map(drop),
                            Err(error) => Err(error),
                        }
                    } else {
                        Err(MutationError::Cancelled)
                    };
                    let result = match (ended, setup) {
                        (Ok(()) | Err(MutationError::Cancelled), Some(work)) => {
                            queue.run_setup(&worker_id, &work, &cancel).await
                        }
                        // A complete change has saved its success, so nothing is left of this one.
                        (Err(MutationError::Cancelled), None) => {
                            Err(WorkFailure::Failed(InstallError::ContentInterrupted))
                        }
                        (ended, _) => queue.content_outcome(&instance, ended, &cancel),
                    };
                    queue.finish(&worker_id, result);
                })
                .map_err(|_| InstallError::Closed)?;
            let queue = self.clone();
            let id = id.to_owned();
            let (sender, joined) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                queue.join_worker(&id, task).await;
                drop(queue);
                let _ = sender.send(());
            });
            Ok(joined)
        })();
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

    /// All files of this version are in their place, so it is ready.
    async fn record_version(
        &self,
        pin: &GenerationPin,
        installed: InstalledFiles,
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
                let receipt = ActivatedVersion::from(installed).verify(pin, &workers)?;
                let encoded = encode(receipt.files())?;
                storage.transaction(|db| {
                    db.execute(
                        "INSERT OR REPLACE INTO installed_versions
                         (version_id,inventory_json,is_ready,quick_play)
                         VALUES(?1,?2,1,?3)",
                        params![
                            receipt.files().version_id,
                            encoded,
                            crate::launch::quick_play::supported(receipt.version()),
                        ],
                    )
                    .map(drop)
                    .map_err(InstallError::from)
                })?;
                inventories.insert(&receipt);
                Ok(())
            })
            .await
            .unwrap_or(Err(InstallError::Failed))
            .inspect_err(|error| {
                tracing::warn!(?error, "The installed version could not be recorded.");
            })
    }

    fn progress(&self, id: &str, event: DownloadProgress) {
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
        let stopped = entry
            .setup
            .as_ref()
            .filter(|_| outcome != InstallOutcome::Succeeded);
        if end_row(&self.inner.storage, id, stopped).is_err() {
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
        if state.active.as_deref() == Some(id) {
            state.active = None;
        }
        state.queued.retain(|queued| queued != id);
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
        }
        if setup_changed {
            state.registry_revision = state.registry_revision.saturating_add(1);
        }
        publish(&self.inner, &mut state);
    }
}

/// The folder an installation writes into.
struct InstallFolder {
    files: GameFolder,
    /// The version was installed before, but something is wrong with it.
    is_repair: bool,
}

enum WorkFailure {
    Failed(InstallError),
    /// A refusal with a player-readable detail.
    Explained(InstallError, String),
    /// The change is done, except for what the detail tells.
    Partly(String),
    /// The content journal still has to finish or undo the change.
    Unsettled,
}

fn failed(install_id: &str, error: &LoaderError) -> InstallError {
    let (file, request) = match error {
        LoaderError::Io(error) | LoaderError::Download(DownloadError::File(error)) => {
            (Some(error), None)
        }
        LoaderError::Download(DownloadError::Fetch(error)) => (None, Some(error)),
        _ => (None, None),
    };
    tracing::warn!(
        install_id,
        category = error.category(),
        io_kind = ?file.map(std::io::Error::kind),
        raw_os_error = file.and_then(std::io::Error::raw_os_error),
        http_status = request.and_then(FetchError::status),
        is_timeout = request.map(FetchError::is_timeout),
        "An installation failed"
    );
    error.into()
}

impl From<InstallError> for WorkFailure {
    fn from(error: InstallError) -> Self {
        Self::Failed(error)
    }
}

/// Has the next check read again what runs, after its game did not come up.
pub(crate) fn doubt_version(
    storage: &MetadataStore,
    installed: &InstalledVersionReceipt,
) -> Result<(), InstallError> {
    update_version(storage, &installed.doubt(), None)
}

/// Unless somebody changed what was `known`.
fn update_version(
    storage: &MetadataStore,
    version: &ActivatedVersion,
    known: Option<&str>,
) -> Result<(), InstallError> {
    let encoded = encode(version)?;
    storage.transaction(|db| {
        db.execute(
            "UPDATE installed_versions SET inventory_json=?2, is_ready=1
             WHERE version_id=?1 AND inventory_json=ifnull(?3,inventory_json)",
            params![version.version_id, encoded, known],
        )?;
        Ok(())
    })
}

fn encode(version: &ActivatedVersion) -> Result<String, InstallError> {
    serde_json::to_string(version).map_err(|_| InstallError::Storage)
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
                && selections.len() <= MAX_CHANGED_CONTENT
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
                && canonical_ids.len() <= MAX_CHANGED_CONTENT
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
/// Only unfinished work has a row. A setup that did not succeed waits for the player.
fn end_row(
    storage: &MetadataStore,
    id: &str,
    stopped: Option<&SetupWork>,
) -> Result<(), InstallError> {
    storage.transaction(|db| {
        db.execute("DELETE FROM install_queue WHERE id=?1", [id])?;
        if let Some(setup) = stopped {
            mark_setup(db, setup.instance().record().instance.id.as_str(), true)?;
        }
        Ok(())
    })
}

fn settles_first(storage: &MetadataStore, instance_id: &str) -> bool {
    instance_id.parse().is_ok_and(|id| {
        crate::content::install::has_pending(storage, &id).unwrap_or(false)
            && !has_pending_setup(storage, &id).unwrap_or(false)
    })
}

fn start_response(status: &InstallStatusResponse) -> InstallStartResponse {
    InstallStartResponse {
        install_id: status.install_id.clone(),
        operation_id: status.operation_id.clone(),
        view_model: status.view_model.clone(),
    }
}
/// What stopped the content of a new instance.
fn setup_failure(error: InstanceError) -> MutationError {
    match error {
        InstanceError::Content(error) => error,
        InstanceError::Cancelled => MutationError::Cancelled,
        InstanceError::SettlementRequired => MutationError::Pending,
        InstanceError::Files(trouble) => MutationError::Files(trouble),
        InstanceError::Storage(error) => MutationError::Storage(error),
        _ => MutationError::Changed,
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
        MutationError::NeedsLoader(_) => InstallError::NoLoaderFits,
        MutationError::Integrity | MutationError::Pack(PackError::Integrity) => {
            InstallError::ContentIntegrity
        }
        MutationError::Capacity | MutationError::Pack(PackError::TooLarge) => {
            InstallError::ContentTooLarge
        }
        MutationError::Files(trouble) => InstallError::Files(*trouble),
        MutationError::Storage(error) => InstallError::Files(error.trouble()),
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
        MutationError::Pending => InstallError::SettlementRequired,
        MutationError::Cancelled
        | MutationError::Content(ContentError::Cancelled)
        | MutationError::Pack(PackError::Cancelled) => InstallError::Cancelled,
        MutationError::Unavailable => InstallError::InstanceInUse,
        MutationError::Download
        | MutationError::Content(ContentError::Provider(_))
        | MutationError::Pack(PackError::Download | PackError::Provider) => InstallError::Failed,
    }
}

fn failure_view(error: InstallError, detail: Option<String>) -> InstallFailureViewModel {
    let (title, tone) = match error {
        InstallError::UpdatesWait => ("Some updates have to wait", Tone::Warn),
        InstallError::ContentIncompatible => ("It doesn't fit", Tone::Err),
        _ => ("Installation failed", Tone::Err),
    };
    let disabled_reason = match error {
        InstallError::UpdatesWait => {
            Some("They can come once their authors publish versions that fit.".into())
        }
        InstallError::ContentRequired
        | InstallError::ContentIncompatible
        | InstallError::NoLoaderFits => Some("Change the instance's content first.".into()),
        InstallError::RuntimeUnavailable => {
            Some("Choose a version supported on this computer.".into())
        }
        _ => None,
    };
    InstallFailureViewModel {
        state_id: "failed".into(),
        title: title.into(),
        tone,
        summary: error.to_string(),
        detail,
        details: Vec::new(),
        retry_action: InstallActionViewModel {
            enabled: disabled_reason.is_none(),
            disabled_reason,
            ..InstallActionViewModel::enabled("retry", "Try again")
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
                axial_minecraft::LoaderError::BuildNotFound(private.into()),
                "The selected loader build is unavailable.",
            ),
        ] {
            let view = serde_json::to_value(failure_view((&failure).into(), None)).unwrap();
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
                DownloadError::JavaUnavailable {
                    component: "jre-legacy".into(),
                    platform: "linux-i386".into(),
                },
                InstallError::RuntimeUnavailable,
                false,
            ),
            (
                DownloadError::File(std::io::Error::from(std::io::ErrorKind::StorageFull)),
                InstallError::Files(FileTrouble::DiskFull),
                true,
            ),
            (
                DownloadError::File(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "/private/path is unsettled",
                )),
                InstallError::Files(FileTrouble::Unknown),
                true,
            ),
            (
                DownloadError::Metadata("wrong at /private/path".into()),
                InstallError::Failed,
                true,
            ),
        ] {
            let cause = InstallError::from(&LoaderError::Download(error));
            assert_eq!(cause, expected);
            let view = serde_json::to_value(failure_view(cause, None)).unwrap();
            let summary = view["summary"].as_str().unwrap();
            assert_eq!(summary, expected.to_string());
            assert!(!summary.contains("/private"), "{summary}");
            assert_eq!(view["retry_action"]["enabled"], retry, "{summary}");
        }
    }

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
            (
                MutationError::Files(FileTrouble::InUse),
                InstallError::Files(FileTrouble::InUse),
            ),
            (MutationError::Integrity, InstallError::ContentIntegrity),
            (MutationError::Capacity, InstallError::ContentTooLarge),
            (
                MutationError::Pack(PackError::Invalid("index")),
                InstallError::ContentInvalid,
            ),
            (
                MutationError::Content(ContentError::Provider(
                    axial_minecraft::fetch::FetchError::Refused,
                )),
                InstallError::Failed,
            ),
            (MutationError::Unavailable, InstallError::InstanceInUse),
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
        InstallQueue::new(storage, library, exclusions, owner, runtime).map(|queue| {
            queue.with_physical_work(super::super::artifacts::tests::fixture_physical_work())
        })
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
        let library = LibraryLifecycle::open(root.path()).unwrap();
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        let exclusions = Exclusions::new();
        let owner = TaskOwner::new(4);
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

    #[tokio::test]
    async fn active_count_excludes_queued_and_terminal_and_counts_all_restored_content() {
        use crate::instances::{
            create::{InstanceService, tests::create},
            directory::{InstanceDirectories, Registry},
        };

        let (_root, storage, library, exclusions, owner, queue) = fixture();
        storage
            .migrate(&[
                crate::instances::directory::MIGRATION,
                crate::instances::create::MIGRATION,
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
        let queue = queue.with_content(
            Arc::new(ContentService::default()),
            Arc::new(ContentMutations::new(directories, owner.clone())),
        );
        let mut ids = Vec::new();
        for (index, instance) in [&first, &first, &first, &second].into_iter().enumerate() {
            let request = InstallQueueRequest::Content {
                instance_id: instance.id.to_string(),
                label: format!("Remove census fixture {index}"),
                action: InstallQueueContentActionRequest::Uninstall {
                    canonical_ids: vec![format!("modrinth:fixture{index}")],
                },
                new_game: None,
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

        mark_running(&storage, &ids[3]);
        let change = "INSERT INTO content_batches VALUES(?1,'{}')";
        storage.execute(change, [second.id.as_str()]).unwrap();
        let runtime = queue.inner.runtime.clone();
        queue.end();
        drop(queue);
        let restored =
            open_queue(storage, library.clone(), exclusions, owner.clone(), runtime).unwrap();
        let snapshot = restored.snapshot();
        let waiting: Vec<_> = snapshot.items.iter().map(|item| &item.queue_id).collect();
        assert_eq!(waiting, [&ids[1], &ids[2]]);
        assert_eq!(snapshot.active.unwrap().queue_id, ids[3]);
        let status = restored.status(&ids[3]).unwrap();
        assert!(!status.done);
        assert_eq!(status.view_model.phase_id, "settlement_required");
        assert_eq!(restored.active_count(), 1);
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
            new_game: None,
        });
        assert_eq!(item_label(&item), "Install selected resource packs");
    }

    pub(crate) async fn install_ready_fixture(queue: &InstallQueue, version: &str) {
        use sha1::Digest;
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
        let client = b"the game";
        let metadata = serde_json::json!({
            "id": version, "type": "release", "mainClass": "org.axial.Fixture",
            "downloads": {"client": {
                "sha1": hex::encode(sha1::Sha1::digest(client)), "size": client.len(),
                "url": "https://example.invalid/client.jar"
            }}
        });
        let metadata = serde_json::to_vec(&metadata).unwrap();
        let folder = pin
            .read_projection()
            .unwrap()
            .join("versions")
            .join(version);
        std::fs::create_dir_all(&folder).unwrap();
        let mut files = Vec::new();
        for (kind, bytes) in [("jar", &client[..]), ("json", &metadata)] {
            std::fs::write(folder.join(format!("{version}.{kind}")), bytes).unwrap();
            files.push(axial_minecraft::files::GameFile {
                path: format!("versions/{version}/{version}.{kind}"),
                sha1: hex::encode(sha1::Sha1::digest(bytes)),
                size: bytes.len() as u64,
                stamp: None,
            });
        }
        let installed = InstalledFiles {
            version_id: version.into(),
            files,
            named_assets: None,
        };
        queue.record_version(&pin, installed).await.unwrap();
        queue.complete(&id, InstallOutcome::Succeeded, None, None);
        let ready = queue.ready_version(&pin, version).await.unwrap();
        assert_eq!(ready.version().id, version);
        crate::install::artifacts::tests::admitted(|workers| ready.revalidate(workers)).unwrap();
    }

    /// The setup ran at the exit, in front of it one that cannot go on.
    #[cfg(unix)]
    pub(crate) async fn interrupted_setup_fixture(
        queue: &InstallQueue,
        work: &SetupWork,
    ) -> (InstallQueue, String, String) {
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
        let broken = InstanceId::new().to_string();
        let instance = work.instance().record().instance.id.as_str();
        queue
            .inner
            .storage
            .transaction(|db| {
                db.execute(
                    "INSERT INTO install_queue SELECT ?1,REPLACE(request_json,?2,?1),
                     REPLACE(target_json,?2,?1),accepted_at-1,is_started FROM install_queue WHERE id=?3",
                    params![broken, instance, id],
                )?;
                db.execute("INSERT INTO instance_setups VALUES(?1,'{}',0)", [&broken])?;
                Ok::<_, InstallError>(())
            })
            .unwrap();
        queue.end();
        let restored = open_queue(
            queue.inner.storage.clone(),
            queue.inner.library.clone(),
            queue.inner.exclusions.clone(),
            queue.inner.owner.clone(),
            queue.inner.runtime.clone(),
        )
        .unwrap();
        (restored, broken, id)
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
        assert!(owner.is_idle());
        queue.end();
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
        queue.end();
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
        restarted.end();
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
        queue.end();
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
        restarted.end();
    }

    #[tokio::test]
    async fn setup_retry_restores_prerequisite_order_and_removal_only_deletes_pristine_instances() {
        use crate::instances::{
            create::InstanceService,
            directory::{InstanceDirectories, Registry},
        };
        for user_edit in [false, true] {
            let (_root, storage, library, exclusions, owner, queue) = fixture();
            storage
                .migrate(&[
                    crate::instances::directory::MIGRATION,
                    crate::instances::create::MIGRATION,
                    crate::content::install::MIGRATION,
                ])
                .unwrap();
            let directories = InstanceDirectories::new(
                Registry::new(storage.clone()),
                library.clone(),
                exclusions.clone(),
            );
            let instances = Arc::new(InstanceService::new(directories.clone(), owner.clone()));
            let content = Arc::new(ContentService::default());
            let mutations = Arc::new(ContentMutations::new(directories, owner.clone()));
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
            queue.end();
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
            restarted.end();
            drop(work);
            drop(blocker);
            owner
                .shutdown(std::time::Duration::from_secs(1))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_change_that_had_not_begun_runs_again_after_a_restart() {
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
            new_game: None,
        };
        let item = InstallItem {
            version_id: "content-target".into(),
            loader: None,
            content: Some(InstallContentItem {
                instance_id,
                label: "Remove fixture".into(),
                action,
                new_game: None,
            }),
        };
        storage.transaction(|db| {
            db.execute("UPDATE install_queue SET request_json=?1,target_json=?2,is_started=1 WHERE id=?3", params![serde_json::to_string(&request).unwrap(), serde_json::to_string(&item).unwrap(), id])?;
            Ok::<_, StorageError>(())
        }).unwrap();
        queue.end();
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner,
            queue.inner.runtime.clone(),
        )
        .unwrap();
        let view = restarted.snapshot();
        assert!(view.active.is_none() && view.failures.is_empty());
        assert_eq!(view.items[0].queue_id, id);
        restarted.end();
        drop(blocker);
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
            queue.end();
        }
    }

    #[tokio::test]
    async fn ready_inventory_is_reused_only_while_every_revision_holds() {
        let (root, storage, library, exclusions, owner, queue) = fixture();
        let version = "retained-inventory-fixture";
        install_ready_fixture(&queue, version).await;
        let runtime = queue.runtime_cache().clone();
        queue.end();
        drop(queue);
        let queue =
            open_queue(storage, library.clone(), exclusions, owner.clone(), runtime).unwrap();
        let pin = library.admit().unwrap();
        let activity = queue.work.begin_activity(|_| 1);
        assert!(queue.warm_version(&pin, version).await.is_none());
        drop(activity);
        let warmed = queue.warm_version(&pin, version).await.unwrap();
        let first = queue.ready_version(&pin, version).await.unwrap();
        assert_eq!(queue.inner.inventories.len(), 1);
        let reused = queue.ready_version(&pin, version).await.unwrap();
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
        queue.end();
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
    async fn a_version_with_an_unreadable_record_has_to_be_installed_again() {
        let (_root, storage, library, _exclusions, _owner, queue) = fixture();
        install_ready_fixture(&queue, "1.21.4").await;
        let pin = library.admit().unwrap();
        queue.ready_version(&pin, "1.21.4").await.unwrap();
        assert!(queue.ready_versions().unwrap().contains_key("1.21.4"));
        queue.inner.inventories.release_idle();
        let damage = |db: &rusqlite::Transaction<'_>| {
            let damage = "UPDATE installed_versions SET inventory_json='{}'";
            Ok::<_, InstallError>(db.execute(damage, [])?)
        };
        storage.transaction(damage).unwrap();
        let refused = queue.ready_version(&pin, "1.21.4").await.map(drop);
        assert_eq!(refused, Err(InstallError::NotReady));
        assert!(queue.ready_versions().unwrap().is_empty());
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
                "SELECT inventory_json FROM installed_versions WHERE version_id=?1",
                [version], |row| row.get(0),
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
                "UPDATE installed_versions SET inventory_json=?1 WHERE version_id=?2",
                params![inventory.to_string(), version],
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
        queue.end();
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
    async fn queued_removal_has_no_payload_effect_and_outlasts_a_restart() {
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
        assert_eq!(restarted.status(&id), Err(InstallError::NotFound));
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
        queue.end();
        let restarted = open_queue(
            storage,
            library,
            exclusions,
            owner,
            queue.runtime_cache().clone(),
        )
        .unwrap();
        restarted.recover_interrupted().await.unwrap();
        let waiting = restarted.snapshot().items;
        assert_eq!(waiting.len(), 2);
        assert_eq!(waiting[0].queue_id, interrupted);
        assert_eq!(waiting[0].install_item.version_id, "interrupted");
        restarted.remove(&interrupted).await.unwrap();
        restarted.end();
        drop(writer);
    }

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn closing_cuts_an_installation_that_the_next_start_goes_on_with() {
        let (_root, storage, library, exclusions, owner, queue) = fixture();
        let server = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let endpoints = InstallTestEndpoints::from_loopback_base_url(&base).unwrap();
        let queue = queue.with_test_endpoints(endpoints);
        queue
            .enqueue(InstallQueueRequest::Vanilla {
                version_id: "1.21.4".into(),
            })
            .await
            .unwrap();
        let patience = std::time::Duration::from_secs(5);
        let accepted = tokio::time::timeout(patience, server.accept()).await;
        let _without_an_answer = accepted.unwrap().unwrap();
        owner.shutdown(patience).await.unwrap();

        let runtime = queue.runtime_cache().clone();
        let next = open_queue(storage, library, exclusions, TaskOwner::new(4), runtime).unwrap();
        let state = next.snapshot();
        assert_eq!(state.items.len(), 1);
        assert_eq!(state.items[0].install_item.version_id, "1.21.4");
        assert!(state.failures.is_empty());
        next.end();
    }

    fn mark_running(storage: &MetadataStore, id: &str) {
        storage
            .transaction(|db| {
                db.execute("UPDATE install_queue SET is_started=1 WHERE id=?1", [id])?;
                Ok::<_, InstallError>(())
            })
            .unwrap();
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
