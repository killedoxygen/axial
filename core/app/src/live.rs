//! Everything that changes by itself reaches the interface through one ordered
//! stream. Each part is sent whole: once when the interface connects, and again
//! after it changed. A reader that was slow or away gets what is true now, so
//! nothing has to be asked again.

use crate::{
    accounts::directory::AccountDirectory,
    faults::{finder::Finder, model::Activity},
    import::{ImportService, ImportState},
    install::{model::InstallQueueStateResponse, queue::InstallQueue},
    instances::{
        model::EnrichedInstance,
        setup::{LibraryView, SetupService},
    },
    launch::session::{SessionManager, SessionPhase, SessionSnapshot},
    settings::{ConfigView, SettingsStore},
    skins::{ProfileMedia, profile_change::SavedSkinsResponse},
    update::{UpdateService, UpdateSnapshot},
};
use async_stream::stream;
use futures_util::stream::{BoxStream, Stream, StreamExt, select_all};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tokio::{select, sync::watch, time::sleep};
use ts_rs::TS;

/// Progress changes hundreds of times a second. Nobody sees more than this.
const PACE: Duration = Duration::from_millis(50);
const IMPORT_PACE: Duration = Duration::from_millis(300);
const FIRST_RECHECK: Duration = Duration::from_millis(250);
const LAST_RECHECK: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, TS)]
#[serde(tag = "part", content = "value", rename_all = "snake_case")]
pub enum Change {
    Installs(InstallQueueStateResponse),
    Library(LibraryView),
    Sessions(Vec<SessionSnapshot>),
    Activity(Activity),
    Skins(SavedSkinsResponse),
    Update(UpdateSnapshot),
    Import(Option<ImportState>),
}

#[derive(Clone)]
pub struct Live {
    pub installs: Arc<InstallQueue>,
    pub setup: Arc<SetupService>,
    pub sessions: SessionManager,
    pub finder: Finder,
    pub skins: Arc<ProfileMedia>,
    pub updates: UpdateService,
    pub import: ImportService,
    pub settings: Arc<SettingsStore>,
    pub accounts: Arc<AccountDirectory>,
}

impl Live {
    pub fn changes(self) -> impl Stream<Item = Change> + Send + 'static {
        let Self {
            installs,
            sessions,
            finder,
            updates,
            ..
        } = self.clone();
        select_all([
            part(installs.subscribe().1, move || {
                Change::Installs(installs.snapshot())
            }),
            part(sessions.subscribe_changes(), move || {
                Change::Sessions(sessions.snapshots())
            }),
            part(finder.changes(), move || {
                Change::Activity(finder.activity())
            }),
            part(updates.subscribe(), move || {
                Change::Update(updates.snapshot())
            }),
            skins(self.skins.clone(), self.accounts.changes()),
            import(self.import.clone()),
            library(self),
        ])
    }
}

fn part<S: Send + Sync + 'static>(
    mut signal: watch::Receiver<S>,
    read: impl Fn() -> Change + Send + 'static,
) -> BoxStream<'static, Change> {
    stream! {
        loop {
            signal.mark_unchanged();
            yield read();
            sleep(PACE).await;
            if signal.changed().await.is_err() {
                return;
            }
        }
    }
    .boxed()
}

/// The saved skins say which one the chosen account wears.
fn skins(
    skins: Arc<ProfileMedia>,
    mut accounts: watch::Receiver<()>,
) -> BoxStream<'static, Change> {
    let mut changed = skins.changes();
    stream! {
        loop {
            match skins.list() {
                Ok(skins) => yield Change::Skins(skins),
                Err(error) => tracing::warn!(%error, "The saved skins could not be read"),
            }
            select! {
                _ = changed.changed() => {}
                _ = accounts.changed() => {}
            }
        }
    }
    .boxed()
}

fn import(import: ImportService) -> BoxStream<'static, Change> {
    let mut started = import.starts();
    stream! {
        loop {
            let state = import.snapshot();
            let working = state.as_ref().is_some_and(|state| state.looking || state.copying);
            yield Change::Import(state);
            if working {
                sleep(IMPORT_PACE).await;
            } else if started.changed().await.is_err() {
                return;
            }
        }
    }
    .boxed()
}

/// The instances and whether each one can be played. Checking them reads many
/// files, so this happens when something changed that the answer depends on,
/// and only another answer is sent.
fn library(live: Live) -> BoxStream<'static, Change> {
    let mut released = live.setup.exclusions().released();
    let mut settings = live.settings.subscribe();
    let mut accounts = live.accounts.changes();
    let (_, mut installs) = live.installs.subscribe();
    stream! {
        let mut sent: Option<LibraryView> = None;
        let mut pause = FIRST_RECHECK;
        loop {
            released = released.resubscribe();
            let defaults = launch_defaults(&settings.borrow_and_update());
            let queue = installs.borrow_and_update().clone();
            let read = live.setup.library().await;
            let mut held = true;
            match read {
                Ok(mut library) => {
                    held = library.instances.iter().any(is_held);
                    if let Some(before) = &sent {
                        library.keep_known(before);
                    }
                    if sent.as_ref() != Some(&library) {
                        sent = Some(library.clone());
                        yield Change::Library(library);
                    }
                }
                Err(error) => tracing::warn!(%error, "The instances could not be read"),
            }
            // An install and a game tell when they are done. Anything else passes by itself.
            let installing = queue.active.is_some();
            let games = live.sessions.snapshots();
            let playing = games.iter().any(|game| game.phase != SessionPhase::Exited);
            let recheck = if held && !installing && !playing {
                pause = (pause * 2).min(LAST_RECHECK);
                pause / 2
            } else {
                pause = FIRST_RECHECK;
                Duration::MAX
            };
            select! {
                _ = released.recv() => {}
                _ = accounts.changed() => {}
                _ = settings.wait_for(|now| launch_defaults(now) != defaults) => {}
                _ = installs.wait_for(|now| {
                    now.registry_revision != queue.registry_revision
                        || (installing && now.active.is_none())
                }) => {}
                () = sleep(recheck) => {}
            }
        }
    }
    .boxed()
}

impl LibraryView {
    /// What is held cannot be checked. Its last answer still counts, unless
    /// something was installed since.
    fn keep_known(&mut self, before: &Self) {
        if self.registry_revision != before.registry_revision {
            return;
        }
        for row in self.instances.iter_mut().filter(|row| is_held(row)) {
            let same = |known: &&EnrichedInstance| {
                known.instance.id == row.instance.id
                    && known.instance.version_id == row.instance.version_id
            };
            if let Some(known) = before.instances.iter().find(same) {
                *row = EnrichedInstance {
                    instance: row.instance.clone(),
                    ..known.clone()
                };
            }
        }
    }
}

fn is_held(row: &EnrichedInstance) -> bool {
    row.launch_action.state_id == "busy"
}

fn launch_defaults(config: &ConfigView) -> impl PartialEq + use<> {
    (
        config.java_path_override.clone(),
        config.max_memory_mb,
        config.min_memory_mb,
        config.jvm_preset,
        config.performance_mode,
    )
}
