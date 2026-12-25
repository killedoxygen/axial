use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::broadcast;

const MAX_KEYS_PER_LEASE: usize = 256;
const MAX_IDENTITY_BYTES: usize = 512;

/// Exact admitted root and artifact identities, never authority to open a path.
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

// Declaration order fixes target-before-artifact ordering. All reservations are
// taken atomically under one short lock; callers cannot wait with a partial set.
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
    Readers(usize),
    Observing(Weak<TargetObservation>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExclusionError {
    InvalidIdentity,
    TooManyKeys,
    Busy,
}

impl fmt::Display for ExclusionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for ExclusionError {}

/// Shared by all conflicting feature consumers in one application composition.
/// Acquire the library pin first, this complete reservation second, then short
/// metadata/filesystem locks. No mutex remains held during effects or I/O.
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

    /// Its holder has finished too, but had to leave the target reserved.
    pub(crate) fn left_unfinished(&self, id: &str) {
        let _ = self.released.send(id.into());
    }

    /// Readiness checks share a marker. An admitted writer replaces it, so
    /// even a completed intervening operation invalidates the old checks.
    pub(crate) fn observe_target(
        &self,
        id: &str,
    ) -> Result<Arc<TargetObservation>, ExclusionError> {
        if !valid_identity(id) {
            return Err(ExclusionError::InvalidIdentity);
        }
        let key = Key::Target(id.into());
        let mut held = self.held.lock().expect("exclusion lock poisoned");
        match held.get(&key) {
            Some(Held::Observing(previous)) => {
                if let Some(active) = previous.upgrade() {
                    return Ok(active);
                }
            }
            Some(_) => return Err(ExclusionError::Busy),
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
        let mut keys = BTreeSet::new();
        let requested = targets
            .into_iter()
            .map(|target| Key::Target(target.into()))
            .chain(artifacts.into_iter().map(Key::Artifact));
        for (index, key) in requested.enumerate() {
            if index >= MAX_KEYS_PER_LEASE {
                return Err(ExclusionError::TooManyKeys);
            }
            let valid = match &key {
                Key::Target(target) => valid_identity(target),
                Key::Artifact(artifact) => {
                    valid_identity(&artifact.root) && valid_identity(&artifact.artifact)
                }
            };
            if !valid {
                return Err(ExclusionError::InvalidIdentity);
            }
            keys.insert(key);
        }
        let mut held = self.held.lock().expect("exclusion lock poisoned");
        if keys.iter().any(|key| match (key, access, held.get(key)) {
            (_, _, None) | (Key::Target(_), _, Some(Held::Observing(_))) => false,
            (Key::Artifact(_), ArtifactAccess::Read, Some(Held::Readers(count))) => {
                count.checked_add(1).is_none()
            }
            _ => true,
        }) {
            return Err(ExclusionError::Busy);
        }
        for key in &keys {
            if matches!((key, access), (Key::Artifact(_), ArtifactAccess::Read)) {
                match held.entry(key.clone()).or_insert(Held::Readers(0)) {
                    // Overflow was checked for every key before any mutation.
                    Held::Readers(count) => *count += 1,
                    _ => unreachable!("artifact conflicts were checked"),
                }
            } else {
                held.insert(key.clone(), Held::Exclusive);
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

fn valid_identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_IDENTITY_BYTES && !value.chars().any(char::is_control)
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

/// Clone only to transfer an existing obligation into a domain-owned guard or
/// receipt. Cloning does not grant another operation independent admission.
#[derive(Clone)]
pub struct ExclusionLease {
    reservation: Arc<Reservation>,
}

impl ExclusionLease {
    pub fn belongs_to(&self, exclusions: &Exclusions) -> bool {
        Arc::ptr_eq(&self.reservation.held, &exclusions.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[track_caller]
    fn assert_busy(result: Result<ExclusionLease, ExclusionError>) {
        assert!(matches!(result, Err(ExclusionError::Busy)));
    }

    #[test]
    fn same_target_conflicts_while_unrelated_targets_progress() {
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
    fn shared_artifact_conflict_never_partially_reserves_target() {
        let exclusions = Exclusions::new();
        let read = exclusions.observe_target("instance-b").unwrap();
        let runtime = ArtifactKey::new("physical-library-1", "java-21");
        let first = exclusions
            .try_acquire(["instance-a"], [runtime.clone()])
            .unwrap();
        assert_busy(exclusions.try_acquire(["instance-b"], [runtime]));
        assert!(read.current());
        assert!(exclusions.try_acquire(["instance-b"], []).is_ok());
        let other = ArtifactKey::new("physical-library-2", "java-21");
        assert!(
            exclusions
                .try_acquire(std::iter::empty::<String>(), [other])
                .is_ok()
        );
        drop(first);
    }

    #[test]
    fn escaped_receipt_keeps_every_reservation_until_settled() {
        let exclusions = Exclusions::new();
        let lease = exclusions
            .try_acquire(["b", "a", "a"], [ArtifactKey::new("root", "runtime")])
            .unwrap();
        let receipt = lease.clone();
        drop(lease);
        assert_busy(exclusions.try_acquire(["a", "b"], []));
        let mut released = exclusions.released();
        assert!(released.try_recv().is_err());
        drop(receipt);
        assert_eq!(released.try_recv().unwrap(), "a");
        assert_eq!(released.try_recv().unwrap(), "b");
        assert!(exclusions.try_acquire(["a", "b"], []).is_ok());
    }

    #[test]
    fn invalid_or_unbounded_requests_reserve_nothing() {
        let exclusions = Exclusions::new();
        assert!(matches!(
            exclusions.try_acquire(["instance-a", ""], []),
            Err(ExclusionError::InvalidIdentity)
        ));
        assert!(matches!(
            exclusions.try_acquire(std::iter::repeat("same"), []),
            Err(ExclusionError::TooManyKeys)
        ));
        assert!(exclusions.try_acquire(["instance-a", "same"], []).is_ok());
    }

    #[test]
    fn lease_belongs_only_to_its_owner() {
        let exclusions = Exclusions::new();
        let artifact = ArtifactKey::new("physical-root", "java-21");
        let lease = exclusions.try_acquire(["instance-a"], [artifact]).unwrap();
        assert!(lease.belongs_to(&exclusions.clone()));
        assert!(!lease.belongs_to(&Exclusions::new()));
    }

    #[test]
    fn sessions_share_artifacts_but_keep_exclusive_targets_and_exclude_installers() {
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

    #[test]
    fn rejected_multikey_reader_and_writer_do_not_publish_partial_reservations() {
        let exclusions = Exclusions::new();
        let shared = ArtifactKey::new("library", "a-shared");
        let exclusive = ArtifactKey::new("library", "z-exclusive");
        let reader = exclusions
            .try_acquire_read_artifacts(["reader"], [shared.clone()])
            .unwrap();
        let writer = exclusions
            .try_acquire(["writer"], [exclusive.clone()])
            .unwrap();
        assert_busy(
            exclusions
                .try_acquire_read_artifacts(["candidate"], [shared.clone(), exclusive.clone()]),
        );
        assert!(exclusions.try_acquire(["candidate"], []).is_ok());
        drop(reader);
        assert!(exclusions.try_acquire(["reader"], [shared.clone()]).is_ok());

        let reader = exclusions
            .try_acquire_read_artifacts(["reader"], [shared.clone()])
            .unwrap();
        let untouched = ArtifactKey::new("library", "0-untouched");
        assert_busy(exclusions.try_acquire(["candidate"], [untouched.clone(), shared]));
        assert!(exclusions.try_acquire(["candidate"], [untouched]).is_ok());
        drop((reader, writer));
    }

    #[test]
    fn cloned_read_receipts_release_only_their_final_reservation() {
        let exclusions = Exclusions::new();
        let artifacts = ArtifactKey::new("library", "managed-game-artifacts");
        let first = exclusions
            .try_acquire_read_artifacts(["instance-a"], [artifacts.clone(), artifacts.clone()])
            .unwrap();
        let receipt = first.clone();
        let last_receipt = receipt.clone();
        let second = exclusions
            .try_acquire_read_artifacts(["instance-b"], [artifacts.clone()])
            .unwrap();
        drop((first, receipt, second));
        assert_busy(exclusions.try_acquire(["instance-b"], [artifacts.clone()]));
        assert_busy(exclusions.try_acquire(["instance-a"], []));
        drop(last_receipt);
        let writer = exclusions
            .try_acquire(["instance-a", "instance-b"], [artifacts.clone()])
            .unwrap();
        let writer_receipt = writer.clone();
        drop(writer);
        let session = || exclusions.try_acquire_read_artifacts(["instance-c"], [artifacts.clone()]);
        assert_busy(session());
        drop(writer_receipt);
        assert!(session().is_ok());
    }

    #[test]
    fn simultaneous_readers_and_writer_cannot_obtain_conflicting_authority() {
        const READERS: usize = 8;
        for _ in 0..16 {
            let exclusions = Exclusions::new();
            let artifacts = ArtifactKey::new("library", "managed-game-artifacts");
            let start = Barrier::new(READERS + 2);
            let session = |index| {
                start.wait();
                exclusions
                    .try_acquire_read_artifacts([format!("instance-{index}")], [artifacts.clone()])
            };
            let (readers, writer) = thread::scope(|scope| {
                let readers: [_; READERS] =
                    std::array::from_fn(|i| scope.spawn(move || session(i)));
                let writer = scope.spawn(|| {
                    start.wait();
                    exclusions.try_acquire(["installer"], [artifacts.clone()])
                });
                start.wait();
                // Retain every successful lease until all decisions are in.
                (
                    readers.map(|reader| reader.join().unwrap()),
                    writer.join().unwrap(),
                )
            });
            if writer.is_ok() {
                readers.into_iter().for_each(assert_busy);
                drop(writer);
            } else {
                assert_busy(writer);
                assert!(readers.iter().all(Result::is_ok));
                drop(readers);
            }

            assert!(exclusions.try_acquire(["installer"], [artifacts]).is_ok());
        }
    }
}
