//! Everything that changes by itself reaches the interface through one ordered
//! stream. Each part is sent whole: once when the interface connects, and again
//! after it changed. A reader that was slow or away gets what is true now, so
//! nothing has to be asked again.

use crate::{
    accounts::directory::AccountDirectory,
    faults::{finder::Finder, model::Activity},
    import::{ImportService, ImportState},
    install::{model::InstallQueueStateResponse, queue::InstallQueue},
    instances::setup::{LibraryView, SetupService},
    launch::session::{SessionManager, SessionSnapshot},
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
            library(self.setup, self.installs),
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

/// The instances and whether each one can be played. Whoever changes one of them holds it while
/// doing so. The queue counts what it changed about the game versions, and it may still have to
/// set an instance up.
fn library(setup: Arc<SetupService>, installs: Arc<InstallQueue>) -> BoxStream<'static, Change> {
    let mut released = setup.exclusions().released();
    let (_, mut queue) = installs.subscribe();
    stream! {
        let mut sent: Option<LibraryView> = None;
        loop {
            released = released.resubscribe();
            let before = work(&queue.borrow_and_update());
            match setup.library() {
                Ok(library) => if sent.as_ref() != Some(&library) {
                    sent = Some(library.clone());
                    yield Change::Library(library);
                },
                Err(error) => tracing::warn!(%error, "The instances could not be read"),
            }
            select! {
                _ = released.recv() => {}
                _ = queue.wait_for(|now| work(now) != before) => {}
            }
        }
    }
    .boxed()
}

fn work(queue: &InstallQueueStateResponse) -> impl PartialEq + use<> {
    let waiting: Vec<_> = queue
        .items
        .iter()
        .map(|item| item.queue_id.clone())
        .collect();
    let active = queue
        .active
        .as_ref()
        .map(|active| active.install_id.clone());
    (queue.registry_revision, active, waiting)
}
