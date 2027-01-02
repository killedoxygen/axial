use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

use crate::library::LibraryId;

/// The game files of a library, which all its instances share.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ArtifactKey(pub LibraryId);

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Target(String),
    Artifact(ArtifactKey),
}

#[derive(Clone, Copy)]
enum ArtifactAccess {
    Read,
    Write,
}

enum Held {
    Exclusive,
    /// A game has it until it ends. Everybody else is done after a moment.
    Playing,
    Readers(usize),
}

/// Somebody else has it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("something else uses it at the moment")]
pub struct ExclusionError;

/// Who has an instance or the shared game files to itself. A lease is taken as
/// a whole or not at all, after the library pin and before any other lock.
#[derive(Clone)]
pub struct Exclusions {
    held: Arc<Mutex<BTreeMap<Key, Held>>>,
    released: broadcast::Sender<String>,
}

impl Default for Exclusions {
    fn default() -> Self {
        Self {
            held: Arc::default(),
            released: broadcast::Sender::new(64),
        }
    }
}

impl Exclusions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Names each target whose exclusive holder has finished with it.
    pub(crate) fn released(&self) -> broadcast::Receiver<String> {
        self.released.subscribe()
    }

    pub(crate) fn is_held(&self, id: &str) -> bool {
        let held = self.held.lock().expect("exclusion lock poisoned");
        held.contains_key(&Key::Target(id.into()))
    }

    pub(crate) fn is_playing(&self, id: &str) -> bool {
        let held = self.held.lock().expect("exclusion lock poisoned");
        matches!(held.get(&Key::Target(id.into())), Some(Held::Playing))
    }

    /// Takes these targets and artifacts for writing.
    pub fn try_acquire<I, S, A>(
        &self,
        targets: I,
        artifacts: A,
    ) -> Result<ExclusionLease, ExclusionError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
        A: IntoIterator<Item = ArtifactKey>,
    {
        self.acquire(targets, artifacts, ArtifactAccess::Write)
    }

    /// Takes these targets for itself and shares the artifacts with other readers,
    /// which keeps writers out. Takes all of them or none.
    pub fn try_acquire_read_artifacts<I, S, A>(
        &self,
        targets: I,
        artifacts: A,
    ) -> Result<ExclusionLease, ExclusionError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
        A: IntoIterator<Item = ArtifactKey>,
    {
        self.acquire(targets, artifacts, ArtifactAccess::Read)
    }

    fn acquire(
        &self,
        targets: impl IntoIterator<Item = impl Into<String>>,
        artifacts: impl IntoIterator<Item = ArtifactKey>,
        access: ArtifactAccess,
    ) -> Result<ExclusionLease, ExclusionError> {
        let keys: BTreeSet<_> = targets
            .into_iter()
            .map(|target| Key::Target(target.into()))
            .chain(artifacts.into_iter().map(Key::Artifact))
            .collect();
        let mut held = self.held.lock().expect("exclusion lock poisoned");
        if keys.iter().any(|key| match (key, access, held.get(key)) {
            (_, _, None) => false,
            (Key::Artifact(_), ArtifactAccess::Read, Some(Held::Readers(_))) => false,
            _ => true,
        }) {
            return Err(ExclusionError);
        }
        for key in &keys {
            if matches!((key, access), (Key::Artifact(_), ArtifactAccess::Read)) {
                match held.entry(key.clone()).or_insert(Held::Readers(0)) {
                    Held::Readers(count) => *count += 1,
                    _ => unreachable!("artifact conflicts were checked"),
                }
            } else {
                let holder = match access {
                    ArtifactAccess::Read => Held::Playing,
                    ArtifactAccess::Write => Held::Exclusive,
                };
                held.insert(key.clone(), holder);
            }
        }
        Ok(ExclusionLease {
            reservation: Arc::new(Reservation {
                held: Arc::clone(&self.held),
                released: self.released.clone(),
                keys,
            }),
        })
    }
}

struct Reservation {
    held: Arc<Mutex<BTreeMap<Key, Held>>>,
    released: broadcast::Sender<String>,
    keys: BTreeSet<Key>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut held = self.held.lock().expect("exclusion lock poisoned");
        for key in &self.keys {
            match held.get_mut(key) {
                Some(Held::Readers(count)) if *count > 1 => *count -= 1,
                _ => {
                    held.remove(key);
                }
            }
        }
        drop(held);
        for key in &self.keys {
            if let Key::Target(target) = key {
                // Usually nobody listens.
                let _ = self.released.send(target.clone());
            }
        }
    }
}

/// Held until its last clone is dropped.
#[derive(Clone)]
pub struct ExclusionLease {
    reservation: Arc<Reservation>,
}

impl ExclusionLease {
    pub fn belongs_to(&self, exclusions: &Exclusions) -> bool {
        Arc::ptr_eq(&self.reservation.held, &exclusions.held)
    }

    pub(crate) fn has_target(&self, id: &str) -> bool {
        self.reservation.keys.contains(&Key::Target(id.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_busy(result: Result<ExclusionLease, ExclusionError>) {
        assert!(result.is_err());
    }

    #[test]
    fn an_instance_has_one_user_at_a_time() {
        let exclusions = Exclusions::new();
        let first = exclusions.try_acquire(["instance-a"], []).unwrap();
        assert_busy(exclusions.try_acquire(["instance-a"], []));
        let other = exclusions.try_acquire(["instance-b"], []).unwrap();
        drop(first);
        assert!(exclusions.try_acquire(["instance-a"], []).is_ok());
        drop(other);
    }

    #[test]
    fn a_lease_lasts_until_its_last_clone_and_says_what_it_released() {
        let exclusions = Exclusions::new();
        let lease = exclusions
            .try_acquire(["b", "a", "a"], [ArtifactKey(LibraryId::new())])
            .unwrap();
        let clone = lease.clone();
        drop(lease);
        assert_busy(exclusions.try_acquire(["a", "b"], []));
        let mut released = exclusions.released();
        assert!(released.try_recv().is_err());
        drop(clone);
        assert_eq!(released.try_recv().unwrap(), "a");
        assert_eq!(released.try_recv().unwrap(), "b");
        assert!(exclusions.try_acquire(["a", "b"], []).is_ok());
    }

    #[test]
    fn games_share_the_game_files_that_an_installation_needs_for_itself() {
        let exclusions = Exclusions::new();
        let artifacts = ArtifactKey(LibraryId::new());
        let session = |id| exclusions.try_acquire_read_artifacts([id], [artifacts]);
        let first = session("instance-a").unwrap();
        let second = session("instance-b").unwrap();
        assert_busy(exclusions.try_acquire_read_artifacts(["instance-a"], []));
        let install = || exclusions.try_acquire(["instance-c"], [artifacts]);
        assert_busy(install());
        drop(first);
        assert_busy(install());
        drop(second);
        let installer = install().unwrap();
        assert_busy(session("instance-a"));
        assert!(exclusions.try_acquire(["instance-a"], []).is_ok());
        drop(installer);
    }
}
