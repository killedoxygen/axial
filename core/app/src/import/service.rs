//! Looks for instances of other launchers and copies the chosen ones, one after
//! another. Nothing of it outlives the application: finished instances belong
//! to their owner, and the creation journal removes an unfinished one.

use super::{
    Found, Launcher, Note, Problem, Version, curseforge, modrinth, official,
    outside::Outside,
    payload::{Counts, Payload},
    places::{Place, System, UserFolders, known},
    prism,
};
use crate::{
    content::{catalog::ContentService, install::MutationError, model::ContentKind},
    instances::{
        create::{ImportedInstance, InstanceService},
        directory::instances_parent,
        model::{InstanceError, InstanceId},
        setup::SetupService,
    },
    library::{ApplicationRootPin, GenerationPin, LibraryLifecycle},
    tasks::{CancellationToken, SpawnError, TaskOwner},
};
use axial_minecraft::download::has_install_space;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use ts_rs::TS;

const MAX_INSTANCES: usize = 4096;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImportError {
    #[error("Axial is still moving instances in.")]
    Busy,
    #[error("The list of instances changed. Choose again.")]
    Changed,
    #[error("Choose at least one instance.")]
    Nothing,
    #[error("The instance library is unavailable. Reconnect the selected library.")]
    LibraryUnavailable,
    #[error("The application is shutting down.")]
    Closed,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct StartImportRequest {
    pub ids: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct ImportState {
    /// Looking for instances, or still adding up their sizes.
    pub looking: bool,
    pub copying: bool,
    pub launchers: Vec<ImportLauncher>,
    pub instances: Vec<ImportInstance>,
    pub free_bytes: Option<u64>,
    /// About the folder the player chose last.
    pub folder_problem: Option<String>,
}

/// A launcher that is on this computer, even without instances.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct ImportLauncher {
    pub launcher: Launcher,
    pub name: String,
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct ImportInstance {
    pub id: u32,
    pub launcher: Launcher,
    pub name: String,
    pub minecraft: Option<String>,
    pub loader_key: String,
    pub loader_version: Option<String>,
    pub mods: usize,
    pub mods_off: usize,
    pub worlds: usize,
    /// Absent until it is known.
    pub bytes: Option<u64>,
    pub last_played: Option<String>,
    /// Why it cannot come along.
    pub problem: Option<String>,
    pub notes: Vec<String>,
    pub progress: ImportProgress,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ImportProgress {
    None,
    Waiting,
    Copying { copied: u64, total: u64 },
    Done { instance_id: InstanceId },
    Failed,
    Stopped,
}

struct Candidate {
    id: u32,
    found: Found,
    /// What installs its exact version, once a provider confirmed it.
    selection: Option<String>,
    problem: Option<Problem>,
    counts: Counts,
    bytes: Option<u64>,
    progress: Progress,
}

#[derive(Clone)]
enum Progress {
    None,
    Waiting,
    Copying {
        copied: Arc<AtomicU64>,
        total: u64,
    },
    Done {
        instance_id: InstanceId,
        notes: Vec<Note>,
    },
    Failed,
    Stopped,
}

#[derive(Default)]
struct State {
    work: Option<Work>,
    next_id: u32,
    launchers: Vec<ImportLauncher>,
    candidates: Vec<Candidate>,
    free_bytes: Option<u64>,
    folder_problem: Option<String>,
}

struct Work {
    copying: bool,
    stopping: bool,
    /// Absent until the accepted task runs.
    cancel: Option<CancellationToken>,
}

struct Inner {
    instances: Arc<InstanceService>,
    setup: Arc<SetupService>,
    content: Arc<ContentService>,
    library: LibraryLifecycle,
    tasks: TaskOwner,
    places: Vec<Place>,
    state: Mutex<State>,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("import state lock poisoned")
    }

    fn update(&self, id: u32, change: impl FnOnce(&mut Candidate)) {
        if let Some(candidate) = self
            .state()
            .candidates
            .iter_mut()
            .find(|candidate| candidate.id == id)
        {
            change(candidate);
        }
    }
}

/// The one running search or import. Whatever ends it, nothing keeps waiting.
struct Working(Arc<Inner>);

impl Working {
    /// Takes the state its caller found free, so two never begin at once.
    fn begin(inner: &Arc<Inner>, mut idle: MutexGuard<'_, State>, copying: bool) -> Self {
        idle.work = Some(Work {
            copying,
            stopping: false,
            cancel: None,
        });
        drop(idle);
        Self(inner.clone())
    }

    fn accept(&self, cancel: &CancellationToken) {
        if let Some(work) = &mut self.0.state().work {
            work.cancel = Some(cancel.clone());
            if work.stopping {
                cancel.cancel();
            }
        }
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.work = None;
        for candidate in &mut state.candidates {
            if matches!(
                candidate.progress,
                Progress::Waiting | Progress::Copying { .. }
            ) {
                candidate.progress = Progress::Stopped;
            }
        }
    }
}

#[derive(Clone)]
pub struct ImportService(Arc<Inner>);

impl ImportService {
    pub fn new(
        instances: Arc<InstanceService>,
        setup: Arc<SetupService>,
        content: Arc<ContentService>,
        library: LibraryLifecycle,
        tasks: TaskOwner,
    ) -> Self {
        let places = UserFolders::current()
            .map(|user| known(System::current(), &user))
            .unwrap_or_default();
        Self::with_places(instances, setup, content, library, tasks, places)
    }

    pub(super) fn with_places(
        instances: Arc<InstanceService>,
        setup: Arc<SetupService>,
        content: Arc<ContentService>,
        library: LibraryLifecycle,
        tasks: TaskOwner,
        places: Vec<Place>,
    ) -> Self {
        Self(Arc::new(Inner {
            instances,
            setup,
            content,
            library,
            tasks,
            places,
            state: Mutex::default(),
        }))
    }

    pub fn snapshot(&self) -> ImportState {
        let state = self.0.state();
        ImportState {
            looking: state.work.as_ref().is_some_and(|work| !work.copying),
            copying: state.work.as_ref().is_some_and(|work| work.copying),
            launchers: state.launchers.clone(),
            instances: state.candidates.iter().map(Candidate::view).collect(),
            free_bytes: state.free_bytes,
            folder_problem: state.folder_problem.clone(),
        }
    }

    /// Looks again in every known place. The previous list and its results go.
    pub fn look(&self) -> Result<ImportState, ImportError> {
        self.search(None)
    }

    /// Adds what is in a folder the player chose.
    pub fn look_in(&self, folder: PathBuf) -> Result<ImportState, ImportError> {
        self.search(Some(folder))
    }

    fn search(&self, folder: Option<PathBuf>) -> Result<ImportState, ImportError> {
        let state = self.0.state();
        match &state.work {
            Some(work) if work.copying || folder.is_some() => return Err(ImportError::Busy),
            Some(_) => {
                drop(state);
                return Ok(self.snapshot());
            }
            None => {}
        }
        let working = Working::begin(&self.0, state, false);
        let root = self
            .0
            .library
            .admit_application_root()
            .map_err(|_| ImportError::LibraryUnavailable)?;
        let pin = self
            .0
            .library
            .admit()
            .map_err(|_| ImportError::LibraryUnavailable)?;
        let service = self.clone();
        // A search has no effects, so it may end with the application.
        self.0
            .tasks
            .try_observe((), move |cancel| async move {
                working.accept(&cancel);
                service.find(folder, &root, &cancel).await;
                tokio::join!(
                    service.check_versions(&pin, &cancel),
                    service.measure(&root, &pin, &cancel)
                );
                drop(working);
            })
            .map_err(closed)?;
        Ok(self.snapshot())
    }

    async fn find(
        &self,
        folder: Option<PathBuf>,
        root: &ApplicationRootPin,
        cancel: &CancellationToken,
    ) {
        let service = self.clone();
        let root = root.clone();
        let cancel = cancel.clone();
        blocking(move || {
            let inner = &service.0;
            let Some(folder) = folder else {
                let (launchers, found) = search_places(&root, &inner.places, &cancel);
                let mut state = inner.state();
                state.launchers = launchers;
                state.candidates.clear();
                state.folder_problem = None;
                state.add(found);
                return;
            };
            let found = Outside::open(&root, &folder)
                .map(|folder| chosen_folder(&root, &folder))
                .unwrap_or_default();
            let mut state = inner.state();
            state.folder_problem = found.is_empty().then(|| {
                format!(
                    "Axial found no instances in “{}”.",
                    folder.file_name().unwrap_or_default().to_string_lossy()
                )
            });
            state.add(found);
        })
        .await;
    }

    /// Asks once for every version whether Axial can install it.
    async fn check_versions(&self, pin: &GenerationPin, cancel: &CancellationToken) {
        let open = self
            .0
            .state()
            .candidates
            .iter()
            .filter(|candidate| candidate.selection.is_none() && candidate.problem.is_none())
            .map(|candidate| (candidate.id, candidate.found.version.clone()))
            .collect::<Vec<_>>();
        let mut answers = Vec::<(Version, Result<String, Problem>)>::new();
        for (id, version) in open {
            if cancel.is_cancelled() {
                return;
            }
            let Version::Known { minecraft, loader } = &version else {
                continue;
            };
            let known = answers
                .iter()
                .find(|(asked, _)| *asked == version)
                .map(|(_, answer)| answer.clone());
            let answer = match known {
                Some(answer) => answer,
                None => {
                    let loader_version = loader
                        .as_ref()
                        .map(|(component, version)| (*component, version.as_str()));
                    let answer = self
                        .0
                        .setup
                        .exact_selection(minecraft, loader_version, pin, cancel)
                        .await
                        .map_err(|_| Problem::Offline)
                        .and_then(|selection| {
                            selection.ok_or_else(|| Problem::NotOffered {
                                minecraft: minecraft.clone(),
                                loader: loader.clone(),
                            })
                        });
                    answers.push((version.clone(), answer.clone()));
                    answer
                }
            };
            self.0.update(id, |candidate| match answer {
                Ok(selection) => candidate.selection = Some(selection),
                Err(problem) => candidate.problem = Some(problem),
            });
        }
    }

    async fn measure(
        &self,
        root: &ApplicationRootPin,
        pin: &GenerationPin,
        cancel: &CancellationToken,
    ) {
        let service = self.clone();
        let root = root.clone();
        let pin = pin.clone();
        let cancel = cancel.clone();
        blocking(move || {
            let inner = &service.0;
            inner.state().free_bytes = free_bytes(&pin);
            let open = inner
                .state()
                .candidates
                .iter()
                .filter(|candidate| {
                    candidate.bytes.is_none()
                        && matches!(candidate.found.version, Version::Known { .. })
                })
                .map(|candidate| (candidate.id, candidate.found.clone()))
                .collect::<Vec<_>>();
            for (id, found) in open {
                let measured = payload(&root, &found).and_then(|payload| {
                    let counts = payload.count()?;
                    inner.update(id, |candidate| candidate.counts = counts);
                    payload.measure(&inner.instances, &cancel)
                });
                match measured {
                    Ok(bytes) => inner.update(id, |candidate| candidate.bytes = Some(bytes)),
                    Err(InstanceError::Cancelled) => return,
                    // The import itself says what is wrong when it is tried.
                    Err(_) => {}
                }
            }
        })
        .await;
    }

    /// Accepts the chosen instances; they are copied in the order of the list.
    pub fn start(&self, request: StartImportRequest) -> Result<ImportState, ImportError> {
        let state = self.0.state();
        if state.work.is_some() {
            return Err(ImportError::Busy);
        }
        if request.ids.is_empty() {
            return Err(ImportError::Nothing);
        }
        let chosen = state
            .candidates
            .iter()
            .filter(|candidate| request.ids.contains(&candidate.id))
            .map(|candidate| {
                // One that failed before may be tried again.
                Some((
                    candidate.id,
                    candidate.found.clone(),
                    candidate.selection.clone()?,
                ))
            })
            .collect::<Option<Vec<_>>>()
            .filter(|chosen| chosen.len() == request.ids.len())
            .ok_or(ImportError::Changed)?;
        let working = Working::begin(&self.0, state, true);
        let root = self
            .0
            .library
            .admit_application_root()
            .map_err(|_| ImportError::LibraryUnavailable)?;
        let pin = self
            .0
            .library
            .admit()
            .map_err(|_| ImportError::LibraryUnavailable)?;
        for (id, ..) in &chosen {
            self.0.update(*id, |candidate| {
                candidate.progress = Progress::Waiting;
                candidate.problem = None;
            });
        }
        let service = self.clone();
        self.0
            .tasks
            .try_spawn(pin.clone(), move |cancel| async move {
                working.accept(&cancel);
                for (id, found, selection) in chosen {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let ended = service
                        .bring(id, found, &selection, &root, &pin, &cancel)
                        .await;
                    service.0.update(id, |candidate| match ended {
                        Ok((instance_id, notes)) => {
                            candidate.progress = Progress::Done { instance_id, notes };
                        }
                        Err(None) => candidate.progress = Progress::Stopped,
                        Err(Some(problem)) => {
                            candidate.progress = Progress::Failed;
                            candidate.problem = Some(problem);
                        }
                    });
                }
                service.0.state().free_bytes = free_bytes(&pin);
                drop(working);
            })
            .map_err(closed)?;
        Ok(self.snapshot())
    }

    /// Ends the current copy without a trace and does not begin the next one.
    /// Finished instances stay.
    pub fn stop(&self) -> ImportState {
        if let Some(work) = &mut self.0.state().work {
            work.stopping = true;
            if let Some(cancel) = &work.cancel {
                cancel.cancel();
            }
        }
        self.snapshot()
    }

    /// `Err(None)` means the player stopped it.
    async fn bring(
        &self,
        id: u32,
        found: Found,
        selection: &str,
        root: &ApplicationRootPin,
        pin: &GenerationPin,
        cancel: &CancellationToken,
    ) -> Result<(InstanceId, Vec<Note>), Option<Problem>> {
        let mut notes = found.notes.clone();
        let mut payload = payload(root, &found).map_err(|_| Some(Problem::NoGameFolder))?;
        let prepared = {
            let payload = payload.clone();
            let instances = self.0.instances.clone();
            let pin = pin.clone();
            let cancel = cancel.clone();
            blocking(move || {
                let bytes = payload.measure(&instances, &cancel)?;
                Ok::<_, InstanceError>((bytes, free_bytes(&pin), payload.content(&cancel)?))
            })
            .await
        };
        let (total, free, files) = prepared.map_err(|error| problem(error, &payload, 0, None))?;
        if let Some(free) = free
            && !has_install_space(free, total)
        {
            return Err(Some(Problem::NoSpace {
                needed: total,
                free,
            }));
        }
        self.0.update(id, |candidate| {
            candidate.bytes = Some(total);
            candidate.progress = Progress::Copying {
                copied: payload.copied.clone(),
                total,
            };
        });
        let mods = files.iter().any(|file| file.kind == ContentKind::Mod);
        match payload.recognise(&self.0.content, files, cancel).await {
            Ok(0) => {}
            Ok(unknown) => notes.push(Note::UnknownMods(unknown)),
            Err(MutationError::Cancelled) => return Err(None),
            Err(_) if mods => notes.push(Note::ModsNotChecked),
            Err(_) => {}
        }
        let import = ImportedInstance {
            name: found.name,
            settings: found.settings.into_instance(),
            last_played_at: found.last_played.unwrap_or_default(),
            payload: payload.clone(),
        };
        let created = self
            .0
            .setup
            .create_imported(import, selection, pin.clone(), cancel.clone())
            .await
            .map_err(|error| problem(error, &payload, total, free_bytes(pin)))?;
        notes.extend(Note::from_left_behind(&payload.left_behind()));
        if !created.install_ready {
            notes.push(Note::NotInstalled);
        }
        Ok((created.instance.id, notes))
    }
}

impl State {
    /// Adds what is not in the list yet.
    fn add(&mut self, found: Vec<Found>) {
        for found in found {
            let known = self.candidates.iter().any(|candidate| {
                let known = &candidate.found;
                known.path == found.path
                    && known.name == found.name
                    && known.version == found.version
            });
            if known || self.candidates.len() >= MAX_INSTANCES {
                continue;
            }
            self.next_id += 1;
            self.candidates.push(Candidate {
                id: self.next_id,
                selection: None,
                problem: match &found.version {
                    Version::Known { .. } => None,
                    Version::Unknown(problem) => Some(problem.clone()),
                },
                counts: Counts::default(),
                bytes: None,
                progress: Progress::None,
                found,
            });
        }
        self.candidates.sort_by_cached_key(|candidate| {
            (
                candidate.found.name.to_lowercase(),
                candidate.found.launcher,
                candidate.id,
            )
        });
    }
}

impl Candidate {
    fn view(&self) -> ImportInstance {
        let (minecraft, loader) = match &self.found.version {
            Version::Known { minecraft, loader } => (Some(minecraft.clone()), loader.clone()),
            Version::Unknown(_) => (None, None),
        };
        ImportInstance {
            id: self.id,
            launcher: self.found.launcher,
            name: self.found.name.clone(),
            minecraft,
            loader_key: loader.as_ref().map_or_else(
                || "vanilla".to_owned(),
                |(component, _)| component.short_key().to_owned(),
            ),
            loader_version: loader.map(|(_, version)| version),
            mods: self.counts.mods,
            mods_off: self.counts.mods_off,
            worlds: self.counts.worlds,
            bytes: self.bytes,
            last_played: self.found.last_played.clone(),
            problem: self
                .problem
                .as_ref()
                .map(|problem| problem.text(self.found.launcher)),
            notes: match &self.progress {
                Progress::Done { notes, .. } => notes,
                _ => &self.found.notes,
            }
            .iter()
            .map(Note::to_string)
            .collect(),
            progress: match &self.progress {
                Progress::None => ImportProgress::None,
                Progress::Waiting => ImportProgress::Waiting,
                Progress::Copying { copied, total } => ImportProgress::Copying {
                    copied: copied.load(Ordering::Relaxed).min(*total),
                    total: *total,
                },
                Progress::Done { instance_id, .. } => ImportProgress::Done {
                    instance_id: instance_id.clone(),
                },
                Progress::Failed => ImportProgress::Failed,
                Progress::Stopped => ImportProgress::Stopped,
            },
        }
    }
}

fn payload(root: &ApplicationRootPin, found: &Found) -> Result<Payload, InstanceError> {
    let source =
        Outside::reopen(root, &found.path).map_err(|_| InstanceError::DirectoryUnavailable)?;
    let with_mods = matches!(&found.version, Version::Known { loader, .. } if loader.is_some());
    Ok(Payload::new(source, found.shared.clone(), with_mods))
}

fn free_bytes(pin: &GenerationPin) -> Option<u64> {
    instances_parent(pin).ok()?.capability().available_bytes()
}

fn problem(
    error: InstanceError,
    payload: &Payload,
    total: u64,
    free: Option<u64>,
) -> Option<Problem> {
    let left = total.saturating_sub(payload.copied.load(Ordering::Relaxed));
    Some(match error {
        InstanceError::Cancelled => return None,
        InstanceError::SettlementRequired => Problem::Unsettled,
        InstanceError::VersionUnavailable => Problem::Offline,
        _ if free.is_some_and(|free| !has_install_space(free, left)) => Problem::NoSpace {
            needed: total,
            free: free.unwrap_or_default(),
        },
        InstanceError::Conflict => Problem::Changed,
        _ => match payload.left_behind().unreadable {
            Some(path) => Problem::Unreadable(path),
            None => Problem::Failed,
        },
    })
}

fn closed(error: SpawnError) -> ImportError {
    tracing::debug!(?error, "an import task was not accepted");
    ImportError::Closed
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

pub(super) fn search_places(
    root: &ApplicationRootPin,
    places: &[Place],
    cancel: &CancellationToken,
) -> (Vec<ImportLauncher>, Vec<Found>) {
    let mut launchers = Vec::<ImportLauncher>::new();
    let mut seen = Vec::new();
    let mut found = Vec::new();
    for place in places {
        if cancel.is_cancelled() {
            break;
        }
        if !place.only_with.is_empty() && !place.only_with.iter().any(|sign| sign.exists()) {
            continue;
        }
        let read = match Outside::open(root, &place.path) {
            Ok(folder) if seen.contains(&folder.path().to_owned()) => continue,
            Ok(folder) => {
                seen.push(folder.path().to_owned());
                launcher_folder(root, place.launcher, &folder)
            }
            Err(error) => Err(error),
        };
        let problem = match read {
            Ok(Some(instances)) => {
                found.extend(instances);
                None
            }
            Ok(None) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => Some(
                if error.kind() == io::ErrorKind::PermissionDenied {
                    "Your system doesn't let Axial read its folder."
                } else {
                    "Axial can't read its folder."
                }
                .to_owned(),
            ),
        };
        match launchers
            .iter_mut()
            .find(|known| known.launcher == place.launcher)
        {
            Some(known) => known.problem = known.problem.take().or(problem),
            None => launchers.push(ImportLauncher {
                launcher: place.launcher,
                name: place.launcher.name().to_owned(),
                problem,
            }),
        }
    }
    (launchers, found.into_iter().map(Found::tidy).collect())
}

/// `None` when the folder does not belong to this launcher.
fn launcher_folder(
    root: &ApplicationRootPin,
    launcher: Launcher,
    folder: &Outside,
) -> io::Result<Option<Vec<Found>>> {
    match launcher {
        Launcher::Prism | Launcher::MultiMc if prism::is_root(folder) => {
            let launcher = prism::launcher(folder);
            let mut found = Vec::new();
            for path in prism::instance_folders(folder) {
                match Outside::open(root, &path) {
                    Ok(folder) => found.extend(prism::instances(&folder, launcher)?),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(Some(found))
        }
        Launcher::Modrinth if modrinth::is_root(folder) => {
            let library = modrinth::read(folder)?;
            let profiles = match &library.moved_to {
                Some(path) => Outside::open(root, path)?.folder("profiles"),
                None => folder.folder("profiles"),
            };
            match profiles {
                Ok(profiles) => Ok(Some(library.instances(&profiles))),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Some(Vec::new())),
                Err(error) => Err(error),
            }
        }
        Launcher::CurseForge => curseforge::instances(folder).map(Some),
        Launcher::Minecraft if official::is_root(folder) => {
            Ok(Some(official::instances(folder, |path| {
                Outside::open(root, path).ok()
            })))
        }
        _ => Ok(None),
    }
}

/// The player may point at a launcher, at its instances or at one of them.
pub(super) fn chosen_folder(root: &ApplicationRootPin, folder: &Outside) -> Vec<Found> {
    let found = one_or_more(root, folder).or_else(|| {
        // Portable installs, `MultiMC.app` and CurseForge keep them deeper.
        [
            "UserData",
            "Data",
            "Instances",
            "instances",
            "minecraft",
            ".minecraft",
        ]
        .iter()
        .find_map(|name| one_or_more(root, &folder.folder(name).ok()?))
        .or_else(|| {
            // A game folder does not describe itself; what is above it may.
            folder.path().ancestors().skip(1).take(2).find_map(|above| {
                let above = Outside::open(root, above).ok()?;
                let mut found = one_or_more(root, &above)?;
                found.retain(|found| found.path.starts_with(folder.path()));
                (!found.is_empty()).then_some(found)
            })
        })
    });
    found
        .unwrap_or_default()
        .into_iter()
        .map(Found::tidy)
        .collect()
}

fn one_or_more(root: &ApplicationRootPin, folder: &Outside) -> Option<Vec<Found>> {
    if prism::is_instance(folder) {
        return Some(vec![prism::instance(folder, prism_launcher(root, folder))]);
    }
    if curseforge::is_instance(folder) {
        return Some(vec![curseforge::instance(folder)]);
    }
    [Launcher::Prism, Launcher::Modrinth, Launcher::Minecraft]
        .into_iter()
        .find_map(|launcher| launcher_folder(root, launcher, folder).ok().flatten())
        .or_else(|| prism::instances(folder, prism_launcher(root, folder)).ok())
        .filter(|found| !found.is_empty())
        .or_else(|| curseforge::instances(folder).ok())
        .filter(|found| !found.is_empty())
}

/// MultiMC and Prism write the same instances; only the folder above tells.
fn prism_launcher(root: &ApplicationRootPin, folder: &Outside) -> Launcher {
    folder
        .path()
        .ancestors()
        .skip(1)
        .take(2)
        .filter_map(|above: &Path| Outside::open(root, above).ok())
        .find(prism::is_root)
        .map_or(Launcher::Prism, |root| prism::launcher(&root))
}
