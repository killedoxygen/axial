use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::broadcast;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ArtifactKey {
    root: String,
    artifact: String,
}

impl ArtifactKey {
    pub fn new(root: impl Into<String>, artifact: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            artifact: artifact.into(),
        }
    }
}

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
    Observing(Weak<TargetObservation>),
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

    pub(crate) fn is_playing(&self, id: &str) -> bool {
        let held = self.held.lock().expect("exclusion lock poisoned");
        matches!(held.get(&Key::Target(id.into())), Some(Held::Playing))
    }

    /// Readiness checks share a marker. An admitted writer replaces it, so
    /// even a completed intervening operation invalidates the old checks.
    pub(crate) fn observe_target(
        &self,
        id: &str,
    ) -> Result<Arc<TargetObservation>, ExclusionError> {
        let key = Key::Target(id.into());
        let mut held = self.held.lock().expect("exclusion lock poisoned");
        match held.get(&key) {
            Some(Held::Observing(previous)) => {
                if let Some(active) = previous.upgrade() {
                    return Ok(active);
                }
            }
            Some(_) => return Err(ExclusionError),
            None => {}
        }
        let read = Arc::new(TargetObservation {
            owner: self.clone(),
            key,
        });
        held.insert(read.key.clone(), Held::Observing(Arc::downgrade(&read)));
        Ok(read)
    }

    /// Reserve exclusive targets and exclusive artifact mutation authority.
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

    /// Reserve exclusive targets and shared artifact use. Independent sessions
    /// can retain the same artifacts, while their presence excludes writers.
    /// No reservation is published unless every target and artifact is compatible.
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
            (_, _, None) | (Key::Target(_), _, Some(Held::Observing(_))) => false,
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

pub(crate) struct TargetObservation {
    owner: Exclusions,
    key: Key,
}

impl TargetObservation {
    fn matches(&self, held: &BTreeMap<Key, Held>) -> bool {
        matches!(held.get(&self.key), Some(Held::Observing(read)) if std::ptr::eq(read.as_ptr(), self))
    }

    pub(crate) fn current(&self) -> bool {
        self.matches(&self.owner.held.lock().expect("exclusion lock poisoned"))
    }
}

impl Drop for TargetObservation {
    fn drop(&mut self) {
        let mut held = self.owner.held.lock().expect("exclusion lock poisoned");
        if self.matches(&held) {
            held.remove(&self.key);
        }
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
        let read = exclusions.observe_target("instance-a").unwrap();
        let other_read = exclusions.observe_target("instance-a").unwrap();
        assert!(read.current() && other_read.current());
        let first = exclusions.try_acquire(["instance-a"], []).unwrap();
        drop(read);
        assert!(exclusions.observe_target("instance-a").is_err());
        assert_busy(exclusions.try_acquire(["instance-a"], []));
        let other = exclusions.try_acquire(["instance-b"], []).unwrap();
        drop(first);
        let fresh = exclusions.observe_target("instance-a").unwrap();
        assert!(!other_read.current());
        drop(other_read);
        assert!(fresh.current());
        drop(fresh);
        assert!(exclusions.try_acquire(["instance-a"], []).is_ok());
        drop(other);
    }

    #[test]
    fn a_lease_lasts_until_its_last_clone_and_says_what_it_released() {
        let exclusions = Exclusions::new();
        let lease = exclusions
            .try_acquire(["b", "a", "a"], [ArtifactKey::new("root", "runtime")])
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
        let artifacts = ArtifactKey::new("library", "managed-game-artifacts");
        let session = |id| exclusions.try_acquire_read_artifacts([id], [artifacts.clone()]);
        let first = session("instance-a").unwrap();
        let second = session("instance-b").unwrap();
        assert_busy(exclusions.try_acquire_read_artifacts(["instance-a"], []));
        let install = || exclusions.try_acquire(["instance-c"], [artifacts.clone()]);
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
