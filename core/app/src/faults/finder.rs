//! Follows every game with mods. When one fails it reads what is left of it,
//! and on request it looks for the mods at fault in a private copy.

use super::{
    evidence::{self, How, Kind, Left, Outside, Point},
    folder::{self, GAME_SETTINGS, jars, known_versions, place, read_pack, settings_of},
    model::{
        Activity, Fault, FaultMod, FaultPlace, FaultReason, FaultState, MissingNeed, ModChange,
        ModVersion,
    },
    pack::{self, Pack},
    runner::{Runner, estimate, failure},
    search::{Case, Failure},
};
use crate::{
    content::{catalog::ContentService, install::ContentMutations},
    guard::{Guard, Threat, site_of},
    install::queue::InstallQueue,
    instances::{
        directory::{InstanceDirectories, ReadInstance},
        model::InstanceId,
    },
    launch::{
        bench::{self, Stage},
        coordinator::LaunchCoordinator,
        mods::{ModListing, ModSet},
        outcome::SessionOutcomeKind,
        session::{SessionManager, SessionPhase, SessionSnapshot},
        tool::blocking,
    },
    storage::{MetadataStore, Migration, StorageError},
    tasks::{CancellationToken, TaskId, TaskOwner},
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};
use tokio::sync::{broadcast, watch};

pub(crate) const MIGRATION: Migration = Migration {
    id: "good_mods.v1",
    sql: "CREATE TABLE good_mods (
        instance TEXT PRIMARY KEY NOT NULL REFERENCES instances(id) ON DELETE CASCADE,
        mods TEXT NOT NULL CHECK(length(mods)<=4194304)
    ) STRICT;",
};

/// How often it looks whether the mods of a failed game were changed.
const LOOKS: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum FaultError {
    #[error("There is nothing to look for here.")]
    NothingToFind,
    #[error("Axial is closing.")]
    Closing,
}

/// One failed game with what is needed to go on from here.
pub(super) struct Record {
    pub(super) view: Fault,
    /// The mods it failed with. Any change makes the record worthless.
    mods: Option<ModListing>,
    /// The same mods, if the player has to say whether they are dangerous.
    suspects: Option<ModSet>,
    pack: Arc<Pack>,
    fault: Arc<Failure>,
    /// How long it was in its world.
    stayed: Duration,
    /// About how long a whole start takes here.
    pace: Duration,
    /// It ran with something that Axial had prepared.
    was_faster: bool,
    /// Runs while there is a search.
    search: Option<TaskId>,
}

impl Record {
    fn new(id: &InstanceId, state: FaultState) -> Self {
        Self {
            view: Fault {
                instance_id: id.clone(),
                place: FaultPlace::Start,
                mods: 0,
                state,
                evidence: Vec::new(),
                changes: Vec::new(),
                search: None,
            },
            mods: None,
            suspects: None,
            pack: Arc::default(),
            fault: Arc::default(),
            stayed: Duration::ZERO,
            pace: Duration::ZERO,
            was_faster: false,
            search: None,
        }
    }
}

#[derive(Clone)]
pub struct Finder {
    pub(super) instances: InstanceDirectories,
    pub(super) launch: LaunchCoordinator,
    installs: InstallQueue,
    pub(super) content: ContentService,
    pub(super) mutations: ContentMutations,
    sessions: SessionManager,
    storage: Arc<MetadataStore>,
    tasks: TaskOwner,
    records: Arc<Mutex<HashMap<InstanceId, Record>>>,
    changed: Arc<watch::Sender<()>>,
}

impl Finder {
    pub fn new(
        instances: InstanceDirectories,
        launch: LaunchCoordinator,
        installs: InstallQueue,
        content: ContentService,
        mutations: ContentMutations,
        sessions: SessionManager,
        storage: Arc<MetadataStore>,
        tasks: TaskOwner,
    ) -> Self {
        Self {
            instances,
            launch,
            installs,
            content,
            mutations,
            sessions,
            storage,
            tasks,
            records: Arc::default(),
            changed: Arc::new(watch::Sender::new(())),
        }
    }

    fn records(&self) -> MutexGuard<'_, HashMap<InstanceId, Record>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, id: &InstanceId, record: Option<Record>) {
        let mut records = self.records();
        match record {
            Some(record) => records.insert(id.clone(), record),
            None => records.remove(id),
        };
        self.changed.send_replace(());
    }

    /// Tells the player only what is new.
    pub(super) fn publish(&self, id: &InstanceId, update: impl FnOnce(&mut FaultState)) {
        let mut records = self.records();
        let Some(record) = records.get_mut(id) else {
            return;
        };
        let before = record.view.state.clone();
        update(&mut record.view.state);
        if record.view.state != before {
            self.changed.send_replace(());
        }
    }

    pub fn activity(&self) -> Activity {
        let mut faults: Vec<_> = self.records().values().map(|r| r.view.clone()).collect();
        faults.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        Activity {
            preparing: self.launch.preparing().borrow().clone(),
            faults,
        }
    }

    /// Resolves when the activity is another one.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Starts the one owner of this work. It ends with the application.
    pub fn follow_games(&self) {
        let this = self.clone();
        let follow = move |cancel| async move { this.follow(cancel).await };
        if self.tasks.try_spawn((), follow).is_err() {
            tracing::warn!("Games that fail will not be explained");
        }
    }

    async fn follow(self, cancel: CancellationToken) {
        let mut sessions = self.sessions.subscribe_changes();
        let mut preparing = self.launch.preparing();
        let guard = self.launch.guard.as_ref();
        let mut threats =
            guard.map_or_else(|| broadcast::Sender::new(1).subscribe(), Guard::threats);
        let mut known = HashSet::new();
        let mut looks = tokio::time::interval(LOOKS);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                changed = sessions.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let current = self.sessions.snapshots();
                    known.retain(|id| current.iter().any(|session| session.session_id == *id));
                    for session in current {
                        self.meet(session, &mut known);
                    }
                }
                changed = preparing.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.changed.send_replace(());
                }
                Ok(threat) = threats.recv() => {
                    let this = self.clone();
                    let _ = blocking(move || {
                        this.warn(threat);
                        Ok(())
                    })
                    .await;
                }
                _ = looks.tick() => self.forget_changed().await,
            }
        }
    }

    fn meet(&self, session: SessionSnapshot, known: &mut HashSet<String>) {
        let id = &session.instance_id;
        let has_ended = session.phase == SessionPhase::Exited;
        let is_searched = self.records().get(id).is_some_and(|r| r.search.is_some());
        if !has_ended {
            // The new start answers better than the old one.
            if !is_searched && self.records().remove(id).is_some() {
                self.changed.send_replace(());
            }
        } else if known.insert(session.session_id.clone()) && !is_searched {
            let this = self.clone();
            let explain = move |cancel: CancellationToken| async move {
                cancel.run(this.explain(session)).await;
            };
            let _ = self.tasks.try_spawn((), explain);
        }
    }

    async fn explain(self, session: SessionSnapshot) {
        let (id, ended) = (session.instance_id.clone(), session.session_id.clone());
        let this = self.clone();
        let read = blocking(move || Ok(this.read(&session))).await;
        let mut record = read.ok().flatten();
        if let Some(record) = &mut record
            && record.view.state.is_guess()
            && self.is_damaged(&id).await
        {
            record.view.state = FaultState::Damaged;
            record.view.search = None;
        }
        // The new start answers better than the old one.
        let newest = self.sessions.snapshot(&id);
        if newest.is_none_or(|session| session.session_id == ended) {
            self.put(&id, record);
        }
    }

    /// Has the files of the game itself checked. A failed start has them read again, and gives
    /// the instance back once it has noted that.
    async fn is_damaged(&self, id: &InstanceId) -> bool {
        let exclusions = self.instances.exclusions();
        let mut released = exclusions.released();
        if exclusions.observe_target(id.as_str()).is_err() {
            while let Ok(other) = released.recv().await {
                if other == id.as_str() {
                    break;
                }
            }
        }
        if let Ok(admitted) = self.instances.admit_read(id) {
            let version = &admitted.record().instance.version_id;
            if let Ok(pin) = self.instances.library().admit() {
                let _ = self.installs.ready_version(&pin, version).await;
            }
        }
        !self.is_ready(id)
    }

    /// Whether the last check found every file of the game, as its page shows it.
    fn is_ready(&self, id: &InstanceId) -> bool {
        let record = self.instances.registry().get_live(id);
        let (Ok(record), Ok(ready)) = (record, self.installs.ready_versions()) else {
            return true;
        };
        ready.contains_key(&record.instance.version_id)
    }

    /// The player can also change the mods in the folder itself, or install the game again.
    async fn forget_changed(&self) {
        let sets: Vec<_> = self
            .records()
            .iter()
            .filter(|(_, record)| record.search.is_none())
            .filter_map(|(id, record)| {
                let is_damaged = record.view.state == FaultState::Damaged;
                Some((id.clone(), record.mods.clone()?, is_damaged))
            })
            .collect();
        if sets.is_empty() {
            return;
        }
        let this = self.clone();
        let changed = blocking(move || {
            let changed = sets
                .into_iter()
                .filter(|(id, mods, is_damaged)| !mods.valid() || *is_damaged && this.is_ready(id));
            Ok(changed.map(|(id, ..)| id).collect::<Vec<_>>())
        });
        for id in changed.await.unwrap_or_default() {
            self.records().remove(&id);
            self.changed.send_replace(());
        }
    }

    /// What a game that ended has to say.
    fn read(&self, session: &SessionSnapshot) -> Option<Record> {
        let id = &session.instance_id;
        let since = SystemTime::UNIX_EPOCH + Duration::from_millis(session.started_at_ms?);
        let admitted = self.instances.admit_read(id).ok()?;
        let loader = admitted.record().instance.loader_key.clone();
        if loader == "vanilla" {
            return None;
        }
        let (game, scoped) = (admitted.folder(), admitted.game_directory());
        let outcome = session.outcome.as_ref()?;
        // Whoever ended the game knows why. Only what it had said itself before still counts.
        let has_failed = outcome.kind == SessionOutcomeKind::Failed
            && !self.sessions.was_ended_from_outside(&session.session_id);
        if has_failed {
            self.put(id, Some(Record::new(id, FaultState::Reading)));
        }
        let (log, mut report) = bench::left_in(scoped, since).ok()?;
        if report.is_empty() {
            let printed = self.sessions.logs_by_session_id(&session.session_id);
            let printed = printed.iter().flatten().map(|entry| entry.text.as_str());
            report = bench::aborted(printed);
        }
        let stage = Stage::of(&log);
        if !has_failed && !bench::is_fatal(&log) && report.is_empty() {
            if stage == Stage::Loaded {
                self.remember(&admitted);
            }
            return None;
        }
        let mods = ModListing::of(scoped).ok()?;
        let pack = read_pack(game, &loader).ok()?;
        if pack.mods.is_empty() {
            return None;
        }
        let mut record = Record::new(id, FaultState::Reading);
        let view = &mut record.view;
        view.place = place(game, &log, since);
        let left = Left {
            log,
            report,
            ..Left::default()
        };
        let reading = evidence::read(&left, &pack);
        let named = reading.named();
        let is_certain = named.first().is_some_and(|point| point.how.is_firm());
        // A game that closed normally only counts if its loader had refused it.
        if !has_failed && !is_certain && reading.needs.is_empty() {
            return None;
        }
        view.mods = pack.mods.len();
        view.changes = self.changes_of(&admitted, &pack);
        view.evidence = evidence_of(&reading.headline, &named);
        view.state = match reading.kind {
            Some(Kind::Memory) => FaultState::OutOfMemory,
            Some(Kind::OldJava) => FaultState::OldJava {
                mods: mods_of(&pack, named.iter().map(|point| point.who).take(1)),
            },
            Some(Kind::Needs) if !reading.needs.is_empty() => FaultState::Needs {
                needs: reading
                    .needs
                    .iter()
                    .map(|need| missing(&pack, need))
                    .collect(),
            },
            _ => match &reading.outside {
                Some(Outside { file, is_graphics }) => FaultState::Outside {
                    file: file.clone(),
                    is_graphics: *is_graphics,
                },
                None => named_state(&pack, &reading),
            },
        };
        let can_search = view.place != FaultPlace::Server
            && !matches!(
                view.state,
                FaultState::OutOfMemory | FaultState::OldJava { .. } | FaultState::Needs { .. }
            );
        let stayed = match view.place {
            FaultPlace::World { .. } => folder::stayed(&left.log),
            _ => Duration::ZERO,
        };
        let pace = folder::pace(view.mods, &left.log) + stayed;
        let has_lead = !named.is_empty() || view.changes.len() == 1;
        view.search = can_search.then(|| estimate(view.mods, pace, has_lead));
        let there: Vec<_> = (0..pack.mods.len()).collect();
        let fault = Arc::new(failure(&reading, stage, &pack, &there));
        Some(Record {
            fault,
            stayed,
            pace,
            mods: Some(mods),
            pack: Arc::new(pack),
            was_faster: self.sessions.was_faster(&session.session_id),
            ..record
        })
    }

    /// Mods that must not start before the player has decided.
    fn warn(&self, threat: Threat) {
        let record = self.danger(&threat);
        if !threat.mods.valid() {
            return;
        }
        self.put(&threat.instance, record);
        // The player can have decided while this was read.
        let guard = self.launch.guard.as_ref();
        if guard.is_none_or(|guard| guard.trusts(&threat.mods)) {
            self.put(&threat.instance, None);
        }
    }

    fn danger(&self, threat: &Threat) -> Option<Record> {
        let admitted = self.instances.admit_read(&threat.instance).ok()?;
        let listing = ModListing::of(admitted.game_directory()).ok()?;
        let loader = &admitted.record().instance.loader_key;
        let pack = read_pack(admitted.folder(), loader).ok()?;
        let files = threat.files.keys();
        let mods = files.clone().map(|file| FaultMod {
            file: file.clone(),
            name: pack
                .by_file(file)
                .map_or(file.as_str(), |i| &pack.mods[i].name)
                .to_owned(),
            needed_by: pack.by_file(file).map_or(0, |i| pack.needed_by(i)),
        });
        let signs = threat.files.values().flatten();
        let folder = threat.mods.directory().ok()?;
        let mut sites: BTreeSet<_> = files.map(|file| site_of(&folder.join(file))).collect();
        let state = FaultState::Dangerous {
            mods: mods.collect(),
            site: sites.pop_first().filter(|_| sites.is_empty()).flatten(),
            signs: signs
                .clone()
                .map(|(sign, _)| *sign)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        };
        let mut record = Record::new(&threat.instance, state);
        record.view.evidence = signs.map(|(_, shown)| shown.clone()).collect();
        record.view.mods = pack.mods.len();
        record.mods = Some(listing);
        record.suspects = Some(threat.mods.clone());
        Some(record)
    }

    /// The player knows these mods.
    pub fn trust(&self, id: &InstanceId) -> Result<(), FaultError> {
        let found = self.records().get(id).and_then(|record| {
            let FaultState::Dangerous { mods, .. } = &record.view.state else {
                return None;
            };
            Some((mods.clone(), record.suspects.clone()?))
        });
        let (mods, suspects) = found.ok_or(FaultError::NothingToFind)?;
        let guard = self.launch.guard.as_ref();
        let guard = guard.ok_or(FaultError::NothingToFind)?;
        guard.trust(&suspects, mods.iter().map(|one| &one.file));
        self.put(id, None);
        Ok(())
    }

    /// These mods run well together.
    fn remember(&self, admitted: &ReadInstance) {
        let known = known_versions(admitted.folder());
        let Ok(files) = jars(admitted.folder()) else {
            return;
        };
        let mods = files.into_iter().map(|file| {
            let version = known.get(&file).cloned();
            (file, version)
        });
        let mods: HashMap<_, _> = mods.collect();
        let Ok(mods) = serde_json::to_string(&mods) else {
            return;
        };
        let id = admitted.record().instance.id.to_string();
        let stored = self.storage.execute(
            "INSERT OR REPLACE INTO good_mods(instance, mods) VALUES(?1, ?2)",
            (id, mods),
        );
        if let Err(error) = stored {
            tracing::warn!(%error, "The mods of a good start could not be remembered");
        }
    }

    fn changes_of(&self, admitted: &ReadInstance, pack: &Pack) -> Vec<ModChange> {
        let id = admitted.record().instance.id.to_string();
        let good = self.storage.read::<String, StorageError>(|db| {
            Ok(db.query_row(
                "SELECT mods FROM good_mods WHERE instance=?1",
                [id],
                |row| row.get(0),
            )?)
        });
        let good: Option<HashMap<String, Option<ModVersion>>> =
            good.ok().and_then(|text| serde_json::from_str(&text).ok());
        let Some(good) = good else {
            return Vec::new();
        };
        let known = known_versions(admitted.folder());
        let new = pack
            .mods
            .iter()
            .filter(|found| !good.contains_key(&found.file));
        new.map(|found| {
            let id = known.get(&found.file).map(|version| &version.canonical_id);
            let same = |version: &&ModVersion| Some(&version.canonical_id) == id;
            ModChange {
                file: found.file.clone(),
                name: found.name.clone(),
                before: good.values().flatten().find(same).cloned(),
            }
        })
        .collect()
    }

    /// The player has read it, or did something about it.
    pub fn dismiss(&self, id: &InstanceId) {
        self.stop(id);
        self.records().remove(id);
        self.changed.send_replace(());
    }

    /// Ends the search. What was known before it stays.
    pub fn stop(&self, id: &InstanceId) {
        let search = self.records().get(id).and_then(|record| record.search);
        if let Some(search) = search {
            self.tasks.cancel(search);
        }
    }

    /// Takes over the files that hold the settings a mod or the game stops at.
    pub fn stale_settings(&self, id: &InstanceId) -> Result<Vec<String>, FaultError> {
        let (state, pack) = match self.records().get(id) {
            Some(record) => (record.view.state.clone(), record.pack.clone()),
            None => return Err(FaultError::NothingToFind),
        };
        match state {
            FaultState::NotMods {
                helps_fresh_settings: true,
            } => Ok(GAME_SETTINGS.map(str::to_owned).to_vec()),
            FaultState::Settings { culprit } => {
                let admitted = self.instances.admit_read(id);
                let admitted = admitted.map_err(|_| FaultError::NothingToFind)?;
                let who = pack
                    .by_file(&culprit.file)
                    .ok_or(FaultError::NothingToFind)?;
                Ok(settings_of(admitted.folder(), &pack, who))
            }
            _ => Err(FaultError::NothingToFind),
        }
    }

    /// Starts to look for the mods at fault. A search that runs goes on.
    pub fn search(&self, id: &InstanceId) -> Result<(), FaultError> {
        let mut records = self.records();
        let record = records.get_mut(id).ok_or(FaultError::NothingToFind)?;
        if record.search.is_some() {
            return Ok(());
        }
        let (Some(mods), Some(_)) = (record.mods.clone(), record.view.search) else {
            return Err(FaultError::NothingToFind);
        };
        let (this, id, before) = (self.clone(), id.clone(), record.view.clone());
        let changed = before.changes.iter();
        let changed = changed.filter_map(|change| record.pack.by_file(&change.file));
        let world = match &before.place {
            FaultPlace::World { name } => Some((name.clone(), record.stayed)),
            _ => None,
        };
        let case = Case {
            changed: changed.collect(),
            pack: record.pack.clone(),
            fault: record.fault.clone(),
            goal: match world {
                Some(_) => Stage::World,
                None => Stage::Title,
            },
            was_faster: record.was_faster,
        };
        let pace = record.pace;
        let run = move |cancel: CancellationToken| async move {
            let runner = Runner {
                finder: this.clone(),
                id: id.clone(),
                case,
                mods,
                world,
                pace,
                cancel: cancel.clone(),
            };
            this.launch.set_testing(true);
            let state = runner.run().await;
            this.launch.set_testing(false);
            let unsettled = if cancel.is_cancelled() {
                before.state
            } else {
                FaultState::Stopped
            };
            if let Some(record) = this.records().get_mut(&id) {
                record.search = None;
                record.view.state = state.unwrap_or(unsettled);
            }
            this.changed.send_replace(());
        };
        let search = self.tasks.try_spawn((), run);
        record.search = Some(search.map_err(|_| FaultError::Closing)?.id());
        Ok(())
    }
}

pub(super) fn mods_of(pack: &Pack, some: impl IntoIterator<Item = usize>) -> Vec<FaultMod> {
    let mods = some.into_iter().map(|i| FaultMod {
        file: pack.mods[i].file.clone(),
        name: pack.mods[i].name.clone(),
        needed_by: pack.needed_by(i),
    });
    mods.collect()
}

fn missing(pack: &Pack, need: &evidence::Need) -> MissingNeed {
    let one = |id: &str| mods_of(pack, pack.by_id(id)).pop();
    MissingNeed {
        asker: one(&need.who),
        asker_id: need.who.clone(),
        id: need.what.clone(),
        present: one(&need.what),
        present_version: need.present.clone(),
        wanted: pack::wanted(&need.range),
    }
}

fn named_state(pack: &Pack, reading: &evidence::Reading) -> FaultState {
    let named = reading.named();
    if let Some((one, other)) = reading.rivals {
        return FaultState::Named {
            is_certain: true,
            reason: FaultReason::Clash,
            mods: mods_of(pack, [one, other]),
        };
    }
    let Some(first) = named.first() else {
        return FaultState::Unclear;
    };
    let is_certain = first.how.is_firm();
    let equal = named.iter().take_while(|point| point.how == first.how);
    let mods = equal
        .map(|point| point.who)
        .take(if is_certain { 3 } else { 1 });
    FaultState::Named {
        is_certain,
        reason: match first.how {
            How::Mixin => FaultReason::Misfit,
            _ => FaultReason::Other,
        },
        mods: mods_of(pack, mods),
    }
}

fn evidence_of(headline: &str, named: &[&Point]) -> Vec<String> {
    let mut lines = vec![headline.to_owned()];
    lines.extend(named.iter().take(3).map(|point| point.line.clone()));
    let mut seen = HashSet::new();
    lines.retain(|line| !line.is_empty() && seen.insert(line.clone()));
    lines
}
