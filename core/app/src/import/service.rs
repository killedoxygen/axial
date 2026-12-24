//! Looks for instances of other launchers and copies the chosen ones, one after
//! another. Nothing of it outlives the application: finished instances belong
//! to their owner, and the creation journal removes an unfinished one.

use super::{
    Found, Launcher, Note, Problem, Version,
    outside::Outside,
    payload::Payload,
    places::{Place, System, UserFolders, chosen, known, search},
    settings::drop_refused,
};
use crate::{
    content::{catalog::ContentService, install::MutationError},
    instances::{
        copy::Room,
        create::{ImportedInstance, InstanceService},
        directory::instances_parent,
        model::{InstanceError, InstanceId, InstanceResult},
        setup::SetupService,
    },
    library::{ApplicationRootPin, GenerationPin, LibraryLifecycle},
    tasks::{CancellationToken, SpawnError, TaskHandle, TaskOwner},
};
use axial_minecraft::download::has_install_space;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use ts_rs::TS;

const MAX_INSTANCES: usize = 4096;
const PICTURE_LIMIT: u64 = 4 * 1024 * 1024;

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
    #[error("There is no picture.")]
    NoPicture,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct StartImportRequest {
    pub ids: Vec<u32>,
    /// Whether the players' own Java arguments come along.
    pub java_arguments: bool,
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

/// A launcher that has instances here, or whose folder cannot be read.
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
    pub picture: bool,
    pub minecraft: Option<String>,
    pub loader_key: String,
    pub loader_version: Option<String>,
    /// The player gave it Java arguments of its own.
    pub java_arguments: bool,
    /// Absent until the instance is measured; the counts are zero until then.
    pub bytes: Option<u64>,
    pub mods: usize,
    pub mods_off: usize,
    pub worlds: usize,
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
    view: ImportInstance,
    found: Found,
    /// What installs its exact version, once a provider confirmed it.
    selection: Option<String>,
    copied: Arc<AtomicU64>,
}

#[derive(Default)]
struct State {
    work: Option<Work>,
    next_id: u32,
    candidates: Vec<Candidate>,
    /// Launchers whose folder cannot be read.
    problems: Vec<(Launcher, &'static str)>,
    free_bytes: Option<u64>,
    folder_problem: Option<String>,
}

/// The one running search or import.
struct Work {
    copying: bool,
    task: TaskHandle<()>,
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

/// Whatever ends the work, nothing keeps waiting for it.
struct Working(Arc<Inner>);

impl Drop for Working {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.work = None;
        for candidate in &mut state.candidates {
            let progress = &mut candidate.view.progress;
            if matches!(
                progress,
                ImportProgress::Waiting | ImportProgress::Copying { .. }
            ) {
                *progress = ImportProgress::Stopped;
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
        self.0.state().view()
    }

    /// The launchers that have something to bring over. This is quick, asks the
    /// player nothing and leaves the list alone.
    pub fn launchers(&self) -> Result<Vec<ImportLauncher>, ImportError> {
        let (root, _) = self.0.admit()?;
        let (asking, open) = self
            .0
            .places
            .iter()
            .filter(|place| place.has_reason())
            .partition::<Vec<_>, _>(|place| place.asks());
        let (found, _) = search(&root, open, &CancellationToken::new());
        let found = found
            .iter()
            .filter(|found| found.version.is_ok())
            .map(|found| found.launcher)
            // What macOS guards is only opened when the player wants to see it.
            .chain(asking.iter().map(|place| place.launcher));
        Ok(launchers(found, &[]))
    }

    /// The picture that another launcher shows for this instance.
    pub fn picture(&self, id: u32) -> Result<(&'static str, Vec<u8>), ImportError> {
        let picture = self
            .0
            .state()
            .candidates
            .iter()
            .find(|candidate| candidate.view.id == id)
            .and_then(|candidate| candidate.found.picture.clone())
            .ok_or(ImportError::NoPicture)?;
        let (root, _) = self.0.admit()?;
        picture
            .parent()
            .zip(picture.file_name().and_then(|name| name.to_str()))
            .and_then(|(folder, name)| {
                let folder = Outside::reopen(&root, folder).ok()?;
                folder.read(name, PICTURE_LIMIT).ok()
            })
            .and_then(|bytes| Some((image_type(&bytes)?, bytes)))
            .ok_or(ImportError::NoPicture)
    }

    /// Looks again in every known place, and the previous list and its results
    /// go, or adds what is in a folder the player chose.
    pub fn look(&self, folder: Option<PathBuf>) -> Result<ImportState, ImportError> {
        let (root, pin) = self.0.admit()?;
        let mut state = self.0.state();
        match &state.work {
            Some(work) if work.copying || folder.is_some() => return Err(ImportError::Busy),
            Some(_) => return Ok(state.view()),
            None => {}
        }
        let inner = self.0.clone();
        // A search has no effects, so it may end with the application.
        let task = self.0.tasks.try_observe((), move |cancel| async move {
            let _working = Working(inner.clone());
            let search = {
                let (inner, root, cancel) = (inner.clone(), root.clone(), cancel.clone());
                move || inner.find(folder, &root, &cancel)
            };
            blocking(search).await;
            let measure = {
                let (inner, pin, cancel) = (inner.clone(), pin.clone(), cancel.clone());
                move || inner.measure(&root, &pin, &cancel)
            };
            tokio::join!(inner.check_versions(&pin, &cancel), blocking(measure));
        });
        state.work = Some(Work {
            copying: false,
            task: task.map_err(closed)?,
        });
        Ok(state.view())
    }

    /// Accepts the chosen instances; they are copied in the order of the list.
    pub fn start(&self, request: StartImportRequest) -> Result<ImportState, ImportError> {
        let (root, pin) = self.0.admit()?;
        let mut state = self.0.state();
        if state.work.is_some() {
            return Err(ImportError::Busy);
        }
        if request.ids.is_empty() {
            return Err(ImportError::Nothing);
        }
        let chosen = state
            .candidates
            .iter()
            .filter(|candidate| request.ids.contains(&candidate.view.id))
            .map(|candidate| {
                // One that failed before may be tried again.
                let mut found = candidate.found.clone();
                if !request.java_arguments {
                    found.settings.extra_jvm_args.clear();
                } else if drop_refused(&mut found.settings) {
                    found.notes.push(Note::JavaArguments);
                }
                Some((candidate.view.id, found, candidate.selection.clone()?))
            })
            .collect::<Option<Vec<_>>>()
            .filter(|chosen| chosen.len() == request.ids.len())
            .ok_or(ImportError::Changed)?;
        let inner = self.0.clone();
        let task = self
            .0
            .tasks
            .try_spawn(pin.clone(), move |cancel| async move {
                let _working = Working(inner.clone());
                for (id, found, selection) in chosen {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let ended = inner.bring(id, found, &selection, &root, &pin, &cancel);
                    let ended = ended.await;
                    inner.update(id, |candidate| {
                        let view = &mut candidate.view;
                        view.progress = match ended {
                            Ok((instance_id, notes)) => {
                                view.notes = texts(&notes);
                                ImportProgress::Done { instance_id }
                            }
                            Err(None) => ImportProgress::Stopped,
                            Err(Some(problem)) => {
                                view.problem = Some(problem.text(view.launcher));
                                ImportProgress::Failed
                            }
                        };
                    });
                }
                inner.state().free_bytes = free_bytes(&pin);
            });
        state.work = Some(Work {
            copying: true,
            task: task.map_err(closed)?,
        });
        for candidate in &mut state.candidates {
            if request.ids.contains(&candidate.view.id) {
                candidate.view.progress = ImportProgress::Waiting;
                candidate.view.problem = None;
            }
        }
        Ok(state.view())
    }

    /// Ends the current copy without a trace and does not begin the next one.
    /// Finished instances stay.
    pub fn stop(&self) -> ImportState {
        let state = self.0.state();
        if let Some(work) = &state.work {
            work.task.cancel();
        }
        state.view()
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("import state lock poisoned")
    }

    fn update(&self, id: u32, change: impl FnOnce(&mut Candidate)) {
        let mut state = self.state();
        let mut candidates = state.candidates.iter_mut();
        if let Some(candidate) = candidates.find(|candidate| candidate.view.id == id) {
            change(candidate);
        }
    }

    fn admit(&self) -> Result<(ApplicationRootPin, GenerationPin), ImportError> {
        let root = self.library.admit_application_root();
        root.and_then(|root| Ok((root, self.library.admit()?)))
            .map_err(|_| ImportError::LibraryUnavailable)
    }

    fn find(&self, folder: Option<PathBuf>, root: &ApplicationRootPin, cancel: &CancellationToken) {
        let Some(folder) = folder else {
            let places = self.places.iter().filter(|place| place.has_reason());
            let (found, problems) = search(root, places, cancel);
            let mut state = self.state();
            state.candidates.clear();
            state.problems = problems;
            state.folder_problem = None;
            state.add(found);
            return;
        };
        let found = Outside::open(root, &folder).map(|folder| chosen(&folder));
        let found = found.unwrap_or_default();
        let mut state = self.state();
        state.folder_problem = found.is_empty().then(|| {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            format!("Axial found no instances in “{name}”.")
        });
        state.add(found);
    }

    /// Asks once for every version whether Axial can install it.
    async fn check_versions(&self, pin: &GenerationPin, cancel: &CancellationToken) {
        let mut asking = HashMap::<Version, Vec<u32>>::new();
        for candidate in &self.state().candidates {
            if candidate.selection.is_none()
                && candidate.view.problem.is_none()
                && let Ok(version) = &candidate.found.version
            {
                let ids = asking.entry(version.clone()).or_default();
                ids.push(candidate.view.id);
            }
        }
        for (version, ids) in asking {
            if cancel.is_cancelled() {
                return;
            }
            let loader = version.loader.as_ref();
            let loader = loader.map(|(component, version)| (*component, version.as_str()));
            let answer = self
                .setup
                .exact_selection(&version.minecraft, loader, pin, cancel)
                .await
                .map_err(|_| Problem::Offline)
                .and_then(|selection| selection.ok_or(Problem::NotOffered(version)));
            for id in ids {
                self.update(id, |candidate| match &answer {
                    Ok(selection) => candidate.selection = Some(selection.clone()),
                    Err(problem) => {
                        candidate.view.problem = Some(problem.text(candidate.view.launcher));
                    }
                });
            }
        }
    }

    fn measure(&self, root: &ApplicationRootPin, pin: &GenerationPin, cancel: &CancellationToken) {
        self.state().free_bytes = free_bytes(pin);
        let open = self
            .state()
            .candidates
            .iter()
            .filter(|candidate| candidate.view.bytes.is_none() && candidate.found.version.is_ok())
            .map(|candidate| (candidate.view.id, candidate.found.clone()))
            .collect::<Vec<_>>();
        for (id, found) in open {
            match payload(root, &found).and_then(|payload| payload.survey(&self.instances, cancel))
            {
                Ok(survey) => self.update(id, |Candidate { view, .. }| {
                    view.bytes = Some(survey.bytes);
                    view.mods = survey.mods;
                    view.mods_off = survey.mods_off;
                    view.worlds = survey.worlds;
                }),
                Err(InstanceError::Cancelled) => return,
                // The import itself says what is wrong when it is tried.
                Err(_) => {}
            }
        }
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
        let mut payload = payload(root, &found).map_err(|_| Some(Problem::NoGameFolder))?;
        let prepared = {
            let (payload, instances) = (payload.clone(), self.instances.clone());
            let (pin, cancel) = (pin.clone(), cancel.clone());
            blocking(move || {
                let survey = payload.survey(&instances, &cancel)?;
                let files = payload.content(&survey, &cancel)?;
                Ok::<_, InstanceError>((survey, files, free_bytes(&pin)))
            })
        };
        let (survey, files, free) = prepared
            .await
            .map_err(|error| problem(error, &payload, 0, None))?;
        let total = survey.bytes;
        payload.room = free.map(|free| Room { free, bytes: total });
        self.update(id, |candidate| {
            candidate.copied = payload.copied.clone();
            candidate.view.bytes = Some(total);
            candidate.view.progress = ImportProgress::Copying { copied: 0, total };
        });
        let mut notes = found.notes;
        match payload.recognise(&self.content, files, cancel).await {
            Ok(known) if known < survey.mods => notes.push(Note::UnknownMods(survey.mods - known)),
            Ok(_) => {}
            Err(MutationError::Cancelled) => return Err(None),
            Err(_) if survey.mods > 0 => notes.push(Note::ModsNotChecked),
            Err(_) => {}
        }
        notes.extend(survey.into_notes());
        let import = ImportedInstance {
            name: found.name,
            settings: found.settings,
            last_played_at: found.last_played.unwrap_or_default(),
            payload: payload.clone(),
        };
        let created = self
            .setup
            .create_imported(import, selection, pin.clone(), cancel.clone())
            .await
            .map_err(|error| problem(error, &payload, total, free_bytes(pin)))?;
        if !created.install_ready {
            notes.push(Note::NotInstalled);
        }
        Ok((created.instance.id, notes))
    }
}

impl State {
    fn view(&self) -> ImportState {
        let copying = self.work.as_ref().map(|work| work.copying);
        let instances = self.candidates.iter().map(|candidate| {
            let mut view = candidate.view.clone();
            if let ImportProgress::Copying { copied, total } = &mut view.progress {
                *copied = candidate.copied.load(Ordering::Relaxed).min(*total);
            }
            view
        });
        ImportState {
            looking: copying == Some(false),
            copying: copying == Some(true),
            launchers: launchers(
                self.candidates
                    .iter()
                    .map(|candidate| candidate.view.launcher),
                &self.problems,
            ),
            instances: instances.collect(),
            free_bytes: self.free_bytes,
            folder_problem: self.folder_problem.clone(),
        }
    }

    /// Adds what is not in the list yet.
    fn add(&mut self, found: Vec<Found>) {
        for found in found {
            let known = self.candidates.iter().any(|candidate| {
                let known = &candidate.found;
                (&known.path, &known.name, &known.version)
                    == (&found.path, &found.name, &found.version)
            });
            if known || self.candidates.len() >= MAX_INSTANCES {
                continue;
            }
            self.next_id += 1;
            self.candidates.push(Candidate {
                view: view(self.next_id, &found),
                found,
                selection: None,
                copied: Arc::default(),
            });
        }
        self.candidates
            .sort_by_cached_key(|Candidate { view, .. }| {
                (view.name.to_lowercase(), view.launcher, view.id)
            });
    }
}

fn view(id: u32, found: &Found) -> ImportInstance {
    let version = found.version.as_ref();
    let loader = version.ok().and_then(|version| version.loader.clone());
    ImportInstance {
        id,
        launcher: found.launcher,
        name: found.name.clone(),
        picture: found.picture.is_some(),
        minecraft: version.ok().map(|version| version.minecraft.clone()),
        loader_key: loader
            .as_ref()
            .map_or("vanilla", |(component, _)| component.short_key())
            .to_owned(),
        loader_version: loader.map(|(_, version)| version),
        java_arguments: !found.settings.extra_jvm_args.is_empty(),
        bytes: None,
        mods: 0,
        mods_off: 0,
        worlds: 0,
        last_played: found.last_played.clone(),
        problem: version.err().map(|problem| problem.text(found.launcher)),
        notes: texts(&found.notes),
        progress: ImportProgress::None,
    }
}

fn texts(notes: &[Note]) -> Vec<String> {
    notes.iter().map(Note::to_string).collect()
}

fn launchers(
    found: impl Iterator<Item = Launcher>,
    problems: &[(Launcher, &str)],
) -> Vec<ImportLauncher> {
    let problem = |launcher| problems.iter().find(|(with, _)| *with == launcher);
    found
        .chain(problems.iter().map(|(launcher, _)| *launcher))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|launcher| ImportLauncher {
            launcher,
            name: launcher.name().to_owned(),
            problem: problem(launcher).map(|(_, problem)| (*problem).to_owned()),
        })
        .collect()
}

fn payload(root: &ApplicationRootPin, found: &Found) -> InstanceResult<Payload> {
    let source =
        Outside::reopen(root, &found.path).map_err(|_| InstanceError::DirectoryUnavailable)?;
    let version = found.version.as_ref();
    let with_mods = version.is_ok_and(|version| version.loader.is_some());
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
        _ => match payload.unreadable.get() {
            Some(path) => Problem::Unreadable(path.clone()),
            None => Problem::Failed,
        },
    })
}

fn image_type(bytes: &[u8]) -> Option<&'static str> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"\x89PNG") {
        Some("image/png")
    } else if starts(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if starts(b"GIF8") {
        Some("image/gif")
    } else if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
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
