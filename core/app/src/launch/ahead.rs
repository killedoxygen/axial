//! Prepares launches before anyone presses Play. One launch at a time, only
//! while no game runs and nothing installs, and Play never waits for it.

use super::{
    QuickPlay, compiler,
    coordinator::{LaunchCoordinator, launch_options},
    delivery::Offer,
    linking,
    model::{LaunchAuthContext, LaunchPlanRequest, ValidatedLaunchCommand},
    mods::ModSet,
    newer::NewerJava,
    resources,
    tool::{Stop, blocking},
};
use crate::{
    files::ScopedDirectory,
    install::artifacts::InstalledVersionReceipt,
    instances::model::{InstanceError, InstanceId},
    tasks::{CancellationToken, ExclusionLease},
};
use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, broadcast::error::RecvError, watch};

/// The instances that a player returns to.
const RECENT: usize = 8;
const MAX_WANTED: usize = 16;
const IDLE_POLL: Duration = Duration::from_secs(1);

/// Work that was told to stop once has failed for that reason, even if the machine is idle again.
fn latched(condition: impl Fn() -> bool + Send + Sync + 'static) -> Stop {
    let stopped = AtomicBool::new(false);
    Arc::new(move || {
        let now = stopped.load(Ordering::Relaxed) || condition();
        stopped.store(now, Ordering::Relaxed);
        now
    })
}

#[derive(Default)]
pub(super) struct Ahead {
    wanted: Mutex<VecDeque<InstanceId>>,
    pub(super) changed: Notify,
    /// Deliveries that failed in this run of the application, and mods that wait for the game to translate them.
    failed: Mutex<BTreeSet<[u8; 32]>>,
    /// The instance that is prepared right now.
    pub(super) working: watch::Sender<Option<InstanceId>>,
    /// Only one private copy of a game folder exists at a time.
    pub(super) turn: tokio::sync::Mutex<()>,
    /// The player waits for test starts, and for none of this.
    pub(super) testing: AtomicBool,
}

impl Ahead {
    fn wanted(&self) -> std::sync::MutexGuard<'_, VecDeque<InstanceId>> {
        self.wanted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn failed(&self) -> std::sync::MutexGuard<'_, BTreeSet<[u8; 32]>> {
        self.failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn want(&self, id: InstanceId, first: bool) {
        let mut wanted = self.wanted();
        if first {
            wanted.retain(|other| *other != id);
            wanted.push_front(id);
            wanted.truncate(MAX_WANTED);
        } else if !wanted.contains(&id) && wanted.len() < MAX_WANTED {
            wanted.push_back(id);
        }
        self.changed.notify_one();
    }
}

impl LaunchCoordinator {
    /// Names the instance whose launch is prepared in the background.
    pub fn preparing(&self) -> watch::Receiver<Option<InstanceId>> {
        self.ahead.working.subscribe()
    }

    /// This instance is likely to be played next.
    pub(super) fn anticipate(&self, id: InstanceId) {
        self.ahead.want(id, true);
    }

    fn anticipate_recent(&self) {
        let Ok(mut records) = self.instances.registry().list() else {
            return;
        };
        records.sort_by(|a, b| {
            let time = |record: &crate::instances::model::InstanceRecord| {
                let instance = &record.instance;
                instance
                    .last_played_at
                    .clone()
                    .max(instance.created_at.clone())
            };
            time(b).cmp(&time(a))
        });
        for record in records.into_iter().take(RECENT) {
            self.ahead.want(record.instance.id, false);
        }
    }

    /// The application can end before it has cleaned up after a deleted instance.
    fn anticipate_deleted(&self) {
        let Ok(records) = self.instances.registry().list() else {
            return;
        };
        for id in linking::instances(&self.storage) {
            if records.iter().all(|record| record.instance.id != id) {
                self.ahead.want(id, false);
            }
        }
    }

    fn is_idle(&self) -> bool {
        let work = axial_resource::process_physical_work();
        work.activity().count == 0
            && !self.ahead.testing.load(Ordering::Relaxed)
            && self.installs.is_idle()
            && !work.under_pressure()
            && resources::preparation_headroom(&resources::capture_host()) != Some(false)
    }

    /// Starts the one owner of this work. It ends with the application.
    pub fn prepare_ahead(&self) {
        if !compiler::is_present() {
            return;
        }
        let this = self.clone();
        if self
            .tasks
            .try_spawn(
                (),
                move |cancel| async move { this.look_ahead(cancel).await },
            )
            .is_err()
        {
            tracing::warn!("Launches will not be prepared ahead of Play");
        }
    }

    async fn look_ahead(self, cancel: CancellationToken) {
        let (state, mut installs) = self.installs.subscribe();
        let mut revision = state.registry_revision;
        let mut released = self.instances.exclusions().released();
        self.anticipate_recent();
        self.anticipate_deleted();
        loop {
            let ready = async {
                loop {
                    let wake = self.ahead.changed.notified();
                    if self.ahead.wanted().is_empty() {
                        wake.await;
                    } else {
                        // Related changes tend to follow each other closely.
                        tokio::time::sleep(IDLE_POLL).await;
                        if self.is_idle() {
                            return;
                        }
                    }
                }
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                changed = installs.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let current = installs.borrow_and_update().registry_revision;
                    if current != revision {
                        revision = current;
                        self.anticipate_recent();
                    }
                    continue;
                }
                changed = released.recv() => {
                    // The instance was set up, changed or played.
                    match changed {
                        Ok(id) => {
                            if let Ok(id) = id.parse() {
                                self.anticipate(id);
                            }
                        }
                        Err(RecvError::Lagged(_)) => self.anticipate_recent(),
                        Err(RecvError::Closed) => return,
                    }
                    continue;
                }
                () = ready => {}
            }
            let Some(id) = self.ahead.wanted().pop_front() else {
                continue;
            };
            // Whoever holds the instance now will release it.
            let Ok(unchanged) = self.instances.exclusions().observe_target(id.as_str()) else {
                continue;
            };
            let installs = self.installs.clone();
            let ended = cancel.clone();
            let ahead = self.ahead.clone();
            let stop = latched(move || {
                ended.is_cancelled()
                    || ahead.testing.load(Ordering::Relaxed)
                    || axial_resource::process_physical_work().activity().count != 0
                    || !installs.is_idle()
                    || !unchanged.current()
            });
            let turn = self.ahead.turn.lock().await;
            self.ahead.working.send_replace(Some(id.clone()));
            let prepared = self.rehearse(&id, &cancel, &stop).await;
            self.ahead.working.send_replace(None);
            // An install may have waited for the library.
            self.installs.resume_queued();
            tracing::debug!(instance = %id, prepared = prepared.is_some(), "Launch preparation settled");
            if self.ahead.wanted().is_empty() && !stop() {
                self.clean(stop.clone()).await;
            }
            drop(turn);
            if prepared.is_none() && stop() && !cancel.is_cancelled() {
                self.ahead.want(id, false);
            }
        }
    }

    /// Removes the files of launches that nobody can start any more.
    async fn clean(&self, stop: Stop) {
        let storage = self.storage.clone();
        let library = self.instances.library().clone();
        let cleaned = blocking(move || {
            let pin = library.admit().map_err(std::io::Error::other)?;
            linking::clean(&storage, &pin.managed_library()?, &stop)
        });
        if let Err(error) = cleaned.await {
            tracing::debug!(%error, "Old files stay for now");
        }
    }

    /// Plans the launch as Play would, in a copy of the game folder, then
    /// prepares whatever that launch still lacks.
    async fn rehearse(
        &self,
        id: &InstanceId,
        cancel: &CancellationToken,
        stop: &Stop,
    ) -> Option<()> {
        let storage = self.storage.clone();
        if matches!(self.instances.admit_read(id), Err(InstanceError::NotFound)) {
            let id = id.clone();
            return blocking(move || linking::forget(&storage, &id)).await.ok();
        }
        let Copy {
            command,
            mods,
            game,
            host,
            _library,
        } = Box::pin(self.plan_copy(id, Help::Make(stop), None, cancel)).await?;
        let natives = command.prepared_natives.clone();
        let (own, folder) = (mods.clone(), game.clone());
        let state =
            blocking(move || Ok(own.and_then(|mods| linking::translations(&mods, &folder))));
        let state = state.await.ok().flatten();
        if state.is_some_and(|state| self.ahead.failed().contains(&state)) {
            super::prepare::settle_natives(natives).await;
            return None;
        }
        let prepared = linking::Preparation {
            storage,
            instance: id.clone(),
            command,
            mods,
            game,
            host: host?,
            memory_mb: (resources::capture_host().capacity_mb.unwrap_or(4096) / 3)
                .clamp(1536, 6144),
            stop: stop.clone(),
        }
        .run()
        .await;
        if prepared.as_ref().is_err_and(linking::has_other_java) {
            self.ahead.want(id.clone(), false);
        }
        if prepared.as_ref().is_err_and(linking::waits_for_start) {
            self.ahead.failed().extend(state);
        }
        super::prepare::settle_natives(natives).await;
        prepared.ok()
    }

    /// Plans the launch as Play would, without an account, for a copy of the game folder.
    pub(super) async fn plan_copy(
        &self,
        id: &InstanceId,
        help: Help<'_>,
        world: Option<&str>,
        cancel: &CancellationToken,
    ) -> Option<Copy> {
        let admitted = self.instances.admit_read(id).ok()?;
        let instance = &admitted.record().instance;
        let game = admitted.game_directory();
        let pin = game.pin();
        let _library = self
            .instances
            .exclusions()
            .try_acquire_read_artifacts(
                std::iter::empty::<String>(),
                [crate::install::queue::library_artifact(
                    &pin.library_id().to_string(),
                )],
            )
            .ok()?;
        let global = self.settings.current().ok()?;
        let settings = instance.settings.effective(&global).ok()?;
        let capacity = resources::capture_host().capacity_mb;
        let mods = ModSet::count(instance, game).await;
        let heap = resources::decide_heap(settings.heap, capacity, 0, mods);
        let mut options = launch_options(&settings, heap).ok()?;
        let is_helped = !matches!(help, Help::None);
        if is_helped && !super::coordinator::optimizes(&settings, &options) {
            return None;
        }
        let operation = pin.managed_library().ok()?;
        let library = pin.read_projection().ok()?;
        let installed = self
            .installs
            .ready_version_ahead(pin, &instance.version_id)
            .await
            .ok()?;
        // These get their own files into the game folder first.
        if !installed.game_folder_files().ok()?.is_empty() {
            return None;
        }
        let required = installed.version().java_for(&instance.minecraft_version);
        // The first launch needs this runtime as well.
        let path = if is_helped { "" } else { &settings.java_path };
        let own = self.runtime_discovery(&settings, &required);
        let own = Box::pin(own.prepare_for_launch(&required, path, cancel));
        let own = own.await.ok()?;
        let mods = self.admitted_mods(instance, game).await.ok()?;
        // With mods, a release that was made for Java 8 keeps its original start. In a prepared Forge
        // 1.16.5 on Windows, one picture in twenty took 4 to 7 % longer on either Java, and up to
        // 1.12.2 nobody could show that it needs no more work in a world.
        if matches!(help, Help::Make(_)) && mods.is_some() && required.major_version == 8 {
            return None;
        }
        let mut newer = None;
        let mut host = None;
        if is_helped {
            let installs = matches!(help, Help::Make(_));
            let find = NewerJava::find(
                self,
                &installed,
                instance,
                &options,
                mods.as_ref(),
                installs,
                cancel,
            );
            newer = Box::pin(find).await;
        }
        if let Help::Make(stop) = help {
            let publication = operation.clone();
            blocking(move || compiler::publish(&publication))
                .await
                .ok()?;
            let java = if required.major_version >= 17 {
                own.managed.clone()?
            } else if let Some(host) = self.runtimes.compiler_host(cancel).await {
                host
            } else {
                let java = super::newer::version();
                let provision = self.runtimes.prepare_for_launch(&java, "", cancel);
                Box::pin(provision).await.ok()?.managed?
            }
            .component()
            .java_executable_path();
            if let Some(newer) = &mut newer
                && let Err(error) = newer
                    .check(&java, own.probe.executable(), &library, stop)
                    .await
            {
                tracing::info!(kind = ?error.kind(), "The mods could not be checked for a newer Java");
                if stop() {
                    return None;
                }
            }
            host = Some(java);
        }
        let newer = newer.filter(NewerJava::runs);
        let runtime = newer.as_ref().map_or(own, |newer| newer.runtime.clone());
        if is_helped && runtime.managed.is_none() {
            return None;
        }
        options.launcher_args = super::jvm::proven_launcher_args(
            options.performance_mode,
            &options.jvm_preset,
            resources::room(&settings),
            &runtime.probe,
            cancel.cancelled(),
        )
        .await
        .ok()?;

        let environment = super::plan::environment(options.resolution.is_some());
        let mut offer = Offer::default();
        if is_helped {
            let lookup = async |installed: &InstalledVersionReceipt| {
                Offer::lookup(
                    &self.storage,
                    instance,
                    installed,
                    &library,
                    &environment,
                    &operation,
                )
                .await
                .unwrap_or_default()
            };
            offer = lookup(&installed).await;
            if offer.refused {
                return None;
            }
            let missing = offer.build.take();
            if let Help::Make(stop) = help
                && let Some(host) = &host
                && let Some(build) =
                    missing.filter(|build| !self.ahead.failed().contains(&build.key()))
            {
                let key = build.key();
                let made = build.run(installed.clone(), host, cancel, stop).await;
                if stop() {
                    return None;
                }
                if let Err(error) = made {
                    tracing::info!(kind = ?error.kind(), "A launch keeps its original classes");
                    self.ahead.failed().insert(key);
                }
                offer = lookup(&installed).await;
            }
            if mods.as_ref().is_some_and(|mods| !mods.valid()) {
                // Someone changed them meanwhile.
                self.ahead.want(id.clone(), false);
                return None;
            }
            if let Some(delivery) = &offer.ready {
                options.delivery = Some(delivery.clone());
                let user = id.clone();
                let delivery = delivery.clone();
                blocking(move || delivery.claim(&user)).await.ok()?;
            }
        }
        let quick_play = match world {
            Some(name) => {
                let world = QuickPlay::World { name: name.into() };
                Some(world.prepare(game).ok()?)
            }
            None => None,
        };
        let natives = installed
            .prepare_natives(
                &operation,
                &library,
                &environment,
                Some(self.installs.natives()),
                offer.natives(),
            )
            .await
            .ok()?
            .map(Arc::new);
        let command = super::plan::build_admitted(
            LaunchPlanRequest {
                quick_play,
                library_operation: operation,
                game_dir: linking::folder(&library),
                library_dir: library,
                target_version_id: instance.minecraft_version.clone(),
                auth: LaunchAuthContext::offline("Player"),
                runtime: runtime.probe,
                managed_launch: runtime.managed,
                newer,
                installed,
                prepared_natives: natives.clone(),
                game_assets: None,
                settings: options,
            },
            &axial_resource::process_physical_work(),
            cancel,
        )
        .await;
        let Ok(command) = command else {
            super::prepare::settle_natives(natives).await;
            return None;
        };
        Some(Copy {
            command,
            mods,
            game: game.clone(),
            host,
            _library,
        })
    }
}

/// What a launch gets that Axial prepares ahead of Play.
pub(super) enum Help<'a> {
    None,
    /// Only what is there already.
    Ready,
    /// Also what is missing, until this says no.
    Make(&'a Stop),
}

/// A planned launch in a copy of the game folder. It has to be closed.
pub(super) struct Copy {
    pub(super) command: ValidatedLaunchCommand,
    pub(super) mods: Option<ModSet>,
    /// The folder that is copied.
    pub(super) game: ScopedDirectory,
    /// Runs the compiler, not the game. Only there while something is made.
    host: Option<PathBuf>,
    pub(super) _library: ExclusionLease,
}

impl Copy {
    /// Gives back what the plan holds. No game may use it any more.
    pub(super) async fn close(self) {
        super::prepare::settle_natives(self.command.prepared_natives.clone()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_had_to_stop_does_not_resume() {
        let busy = Arc::new(AtomicBool::new(false));
        let state = busy.clone();
        let stop = latched(move || state.load(Ordering::Relaxed));
        assert!(!stop());
        busy.store(true, Ordering::Relaxed);
        assert!(stop());
        busy.store(false, Ordering::Relaxed);
        assert!(stop());
    }

    #[test]
    fn a_requested_launch_comes_before_recent_ones() {
        let ahead = Ahead::default();
        let ids: Vec<_> = (0..=MAX_WANTED).map(|_| InstanceId::new()).collect();
        for id in &ids {
            ahead.want(id.clone(), false);
        }
        let wanted = || Vec::from(ahead.wanted().clone());
        assert_eq!(wanted(), ids[..MAX_WANTED]);
        ahead.want(ids[MAX_WANTED].clone(), true);
        ahead.want(ids[3].clone(), true);
        assert_eq!(wanted()[..2], [ids[3].clone(), ids[MAX_WANTED].clone()]);
        assert_eq!(wanted().len(), MAX_WANTED);
    }
}
