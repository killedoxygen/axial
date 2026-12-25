//! The profile folder, open in one Axial at a time, and the pins that keep it
//! in use.
//!
//! Lock order is a library pin, sorted target leases, sorted shared-artifact
//! leases, then short metadata/file locks. A pin is retained by every escaped
//! file capability; stopping a request never revokes an accepted operation.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use axial_fs::{
    AbsoluteDirectoryOutsideRootAdmission, Directory, RootRevokeOutcome, RootSession,
    RootSessionAcquireObligation, RootSessionAcquireOutcome, RootSessionError,
};
use axial_minecraft::managed_path::{ManagedLibraryOperation, ManagedLibraryRoot};
use uuid::Uuid;

use crate::files::ScopedDirectory;

/// Metadata identity, never a substitute for an admitted filesystem capability.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LibraryId(Uuid);

impl LibraryId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn parse(value: &str) -> Result<Self, uuid::Error> {
        Uuid::parse_str(value).map(Self)
    }
}

impl Default for LibraryId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for LibraryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("library admission is closed")]
    Closed,
    #[error("the library still has retained work or unsettled effects")]
    RetirementPending,
    #[error("a previous game process has not been proven settled")]
    UnsettledLaunch,
    #[error("filesystem authority check failed")]
    Files(#[from] io::Error),
}

#[must_use = "root acquisition obligations must be reconciled or preserved"]
#[derive(Debug)]
pub enum LibraryOpenOutcome {
    Ready(LibraryLifecycle),
    NoEffect(RootSessionError),
    Unresolved(RootSessionAcquireObligation),
}

#[derive(Clone)]
pub struct LibraryLifecycle {
    root: Arc<Root>,
}

struct Root {
    id: LibraryId,
    path: PathBuf,
    state: Mutex<State>,
    // Dropped in this order: the session goes last.
    managed: Mutex<Option<ManagedLibraryRoot>>,
    session: Mutex<Option<RootSession>>,
    retirement: Mutex<Option<RootRevokeOutcome>>,
    /// Shared with every pin.
    pins: Arc<()>,
}

#[derive(Default)]
struct State {
    closed: bool,
    interrupted_launch: bool,
}

/// Keeps the profile folder in use. Cloning retains the same root.
#[derive(Clone)]
pub struct GenerationPin {
    root: Arc<Root>,
    _held: Arc<()>,
}

impl Root {
    fn directory(&self) -> io::Result<Directory> {
        let session = lock(&self.session);
        let session = session.as_ref().ok_or_else(closed_authority)?;
        // Retained handles alone do not establish that the configured root
        // still names the admitted object.
        session.validate_reset_preflight()?;
        session.root()
    }

    fn in_use(&self) -> bool {
        Arc::strong_count(&self.pins) > 1
    }
}

impl fmt::Debug for GenerationPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenerationPin")
            .field("library_id", &self.root.id)
            .finish_non_exhaustive()
    }
}

impl GenerationPin {
    pub fn library_id(&self) -> LibraryId {
        self.root.id
    }

    pub fn revalidate(&self) -> io::Result<()> {
        self.directory().map(|_| ())
    }

    pub(crate) fn directory(&self) -> io::Result<Directory> {
        self.root.directory()
    }

    pub(crate) fn files(&self) -> io::Result<ScopedDirectory> {
        ScopedDirectory::from_admitted(self.directory()?, self.clone())
    }

    pub fn read_projection(&self) -> io::Result<PathBuf> {
        self.directory()?
            .validate_absolute_projection(&self.root.path)?;
        Ok(self.root.path.clone())
    }

    pub fn managed_library(&self) -> io::Result<ManagedLibraryOperation> {
        self.revalidate()?;
        let mut managed = lock(&self.root.managed);
        if managed.is_none() {
            *managed = Some(ManagedLibraryRoot::from_directory(self.directory()?)?);
        }
        managed
            .as_ref()
            .expect("initialized managed library")
            .try_acquire_retaining(Arc::new(self.clone()))
    }

    /// Read access to a folder of another program. The path must contain no
    /// links, and Axial's own folder is refused.
    pub(crate) fn admit_foreign_directory(&self, path: &Path) -> io::Result<Directory> {
        let session = lock(&self.root.session);
        let session = session.as_ref().ok_or_else(closed_authority)?;
        session.validate_reset_preflight()?;
        match session.admit_absolute_directory_authority_outside_root(path) {
            AbsoluteDirectoryOutsideRootAdmission::Admitted(_) => {
                session.admit_absolute_directory(path)
            }
            AbsoluteDirectoryOutsideRootAdmission::InsideRoot => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the folder belongs to this application",
            )),
            AbsoluteDirectoryOutsideRootAdmission::Unavailable(error) => Err(error),
        }
    }
}

impl fmt::Debug for LibraryLifecycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibraryLifecycle")
            .field("library_id", &self.root.id)
            .field("closed", &lock(&self.root.state).closed)
            .finish_non_exhaustive()
    }
}

impl LibraryLifecycle {
    /// Open an isolated application root. Production composition should use
    /// `open_with_id` with the identity loaded from library metadata.
    pub fn open(path: &Path) -> LibraryOpenOutcome {
        Self::open_with_id(path, LibraryId::new())
    }

    pub fn open_with_id(path: &Path, id: LibraryId) -> LibraryOpenOutcome {
        match RootSession::acquire(path) {
            RootSessionAcquireOutcome::Acquired(session) => LibraryOpenOutcome::Ready(Self {
                root: Arc::new(Root {
                    id,
                    path: path.to_path_buf(),
                    state: Mutex::default(),
                    session: Mutex::new(Some(session)),
                    managed: Mutex::new(None),
                    retirement: Mutex::new(None),
                    pins: Arc::new(()),
                }),
            }),
            RootSessionAcquireOutcome::NoEffect(error) => LibraryOpenOutcome::NoEffect(error),
            RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
                LibraryOpenOutcome::Unresolved(obligation)
            }
        }
    }

    /// Admission and pin creation linearize under the same short mutex.
    pub fn admit(&self) -> Result<GenerationPin, LibraryError> {
        let pin = {
            let state = lock(&self.root.state);
            if state.closed {
                return Err(LibraryError::Closed);
            }
            GenerationPin {
                root: Arc::clone(&self.root),
                _held: Arc::clone(&self.root.pins),
            }
        };
        pin.revalidate()?;
        Ok(pin)
    }

    /// Construct once in composition and share clones.
    pub fn runtime_cache(
        &self,
    ) -> Result<axial_minecraft::runtime::ManagedRuntimeCache, LibraryError> {
        let pin = self.admit()?;
        let directory = {
            let mut managed = lock(&self.root.managed);
            if managed.is_none() {
                *managed = Some(ManagedLibraryRoot::from_directory(pin.directory()?)?);
            }
            managed
                .as_ref()
                .expect("initialized application files")
                .prepare_runtime_directory()?
        };
        let path = directory.project_from(&pin.directory()?, &pin.read_projection()?)?;
        Ok(
            axial_minecraft::runtime::ManagedRuntimeCache::from_directory_retaining(
                directory,
                path,
                Arc::new(pin),
            )?,
        )
    }

    /// Deletes the folders that an exit left on their way out. Blocking I/O
    /// for startup, before anything else removes folders.
    pub fn finish_removals(&self) -> Result<(), LibraryError> {
        let root = self.admit()?.read_projection()?;
        let mut parents = vec![
            root.join("runtime"),
            root.join("compiled"),
            root.join("cache/natives"),
        ];
        for instance in subfolders(&root.join("instances")) {
            parents.push(instance.join("saves"));
            parents.push(instance);
        }
        let mut result = Ok(());
        for folder in parents.iter().flat_map(|parent| subfolders(parent)) {
            let is_leaving = folder
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(axial_fs::PARKED_DIRECTORY_PREFIX));
            if is_leaving && let Err(error) = std::fs::remove_dir_all(folder) {
                result = Err(error.into());
            }
        }
        result
    }

    /// Irreversible admission closure. Existing pins remain usable until their
    /// operations settle; an updater/reset must not force their revocation.
    pub fn close_admission(&self) {
        lock(&self.root.state).closed = true;
    }

    #[cfg(test)]
    pub(crate) fn pins(&self) -> usize {
        Arc::strong_count(&self.root.pins) - 1
    }

    #[cfg(test)]
    pub async fn wait_for_pins(
        &self,
        timeout: std::time::Duration,
    ) -> Result<(), tokio::time::error::Elapsed> {
        tokio::time::timeout(timeout, async {
            while self.root.in_use() {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        })
        .await
    }

    /// Transfer only after every application owner drains. Any failure leaves
    /// the exact session here so the caller can retain and retry preservation.
    pub fn take_reset_session(&self) -> Result<RootSession, LibraryError> {
        self.ensure_no_interrupted_launch()?;
        if !lock(&self.root.state).closed {
            return Err(LibraryError::Closed);
        }
        if self.root.in_use() {
            return Err(LibraryError::RetirementPending);
        }
        let mut managed = lock(&self.root.managed);
        if let Some(root) = managed.as_ref() {
            root.settle()?;
        }
        drop(managed.take());
        lock(&self.root.session).take().ok_or(LibraryError::Closed)
    }

    pub fn revoke_application_root(&self) -> Result<RootRevokeOutcome, LibraryError> {
        Ok(self.take_reset_session()?.revoke())
    }

    /// Set while a game of an earlier run may still use these files. Only
    /// whoever knows that it ended may release it.
    pub(crate) fn fence_interrupted_launch(&self) {
        lock(&self.root.state).interrupted_launch = true;
    }

    pub(crate) fn release_interrupted_launch(&self) {
        lock(&self.root.state).interrupted_launch = false;
    }

    pub fn ensure_no_interrupted_launch(&self) -> Result<(), LibraryError> {
        if lock(&self.root.state).interrupted_launch {
            return Err(LibraryError::UnsettledLaunch);
        }
        Ok(())
    }

    /// Fence new library admission and settle its existing managed effects
    /// without revoking long-lived cache/skin capabilities. The caller first
    /// joins every producer, including read requests which update caches, and
    /// settles the shared runtime cache. Failure leaves this owner intact.
    pub fn try_preserve(&self) -> Result<(), LibraryError> {
        self.close_admission();
        let mut retirement = lock(&self.root.retirement);
        let outcome = match retirement.take() {
            Some(RootRevokeOutcome::Pending(drain)) => drain.try_settle(),
            Some(RootRevokeOutcome::Refused(failure)) => failure.retry(),
            Some(RootRevokeOutcome::Failed(failure)) => failure.retry(),
            Some(outcome) => outcome,
            None => {
                if let Some(managed) = lock(&self.root.managed).as_ref() {
                    managed.settle()?;
                }
                // An older game or a long-lived capability still uses the
                // folder, or it was given back already.
                if self.ensure_no_interrupted_launch().is_err()
                    || self.root.in_use()
                    || lock(&self.root.session).is_none()
                {
                    return Ok(());
                }
                self.revoke_application_root()?
            }
        };
        if matches!(outcome, RootRevokeOutcome::Revoked) {
            return Ok(());
        }
        *retirement = Some(outcome);
        Err(LibraryError::RetirementPending)
    }
}

fn subfolders(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("library lifecycle lock poisoned")
}

fn closed_authority() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "library root authority is closed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temporary() -> tempfile::TempDir {
        tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
    }

    fn open(path: &Path) -> LibraryLifecycle {
        match LibraryLifecycle::open(path) {
            LibraryOpenOutcome::Ready(owner) => owner,
            LibraryOpenOutcome::NoEffect(error) => panic!("fixture acquisition failed: {error}"),
            LibraryOpenOutcome::Unresolved(obligation) => {
                let result = obligation.acknowledge_preserved();
                assert!(result.is_ok(), "fixture acquisition could not be preserved");
                panic!("fixture acquisition was unresolved")
            }
        }
    }

    fn revoke(owner: &LibraryLifecycle) {
        owner.close_admission();
        assert!(matches!(
            owner.revoke_application_root().unwrap(),
            RootRevokeOutcome::Revoked
        ));
    }

    #[test]
    fn a_start_ends_the_removals_that_an_exit_interrupted() {
        let profile = temporary();
        let folder = |path: &str| profile.path().join(path);
        let parents = [
            "runtime",
            "compiled",
            "cache/natives",
            "instances/one",
            "instances/one/saves",
        ];
        for parent in parents {
            for name in [".axial-dir-park-0a1b/inner", "stays"] {
                std::fs::create_dir_all(folder(parent).join(name)).unwrap();
                std::fs::write(folder(parent).join(name).join("file"), b"content").unwrap();
            }
        }
        let owner = open(profile.path());
        owner.finish_removals().unwrap();
        for parent in parents {
            assert!(!folder(parent).join(".axial-dir-park-0a1b").exists());
            assert!(folder(parent).join("stays/file").exists());
        }
        revoke(&owner);
    }

    #[tokio::test]
    async fn escaped_managed_operation_blocks_reset_until_its_last_clone() {
        let application = temporary();
        let owner = open(application.path());
        let pin = owner.admit().unwrap();
        let operation = pin.managed_library().unwrap();
        let escaped = operation.clone();
        let witness = operation.witness();
        drop((operation, pin));
        owner.close_admission();
        assert!(matches!(
            owner.take_reset_session(),
            Err(LibraryError::RetirementPending)
        ));
        escaped.revalidate().unwrap();
        drop(escaped);
        assert!(owner.wait_for_pins(Duration::from_millis(1)).await.is_err());
        drop(witness);
        owner.wait_for_pins(Duration::from_secs(1)).await.unwrap();
        assert!(matches!(
            owner.revoke_application_root().unwrap(),
            RootRevokeOutcome::Revoked
        ));
    }

    #[test]
    fn preserved_startup_closes_and_releases_a_clean_root() {
        let application = temporary();
        let owner = open(application.path());
        owner.runtime_cache().unwrap().settle().unwrap();
        owner.try_preserve().unwrap();
        owner.try_preserve().unwrap();
        assert!(matches!(owner.admit(), Err(LibraryError::Closed)));
        let reopened = open(application.path());
        revoke(&reopened);
    }

    #[test]
    fn interrupted_launch_fences_reset_and_revoke_but_allows_preservation() {
        let application = temporary();
        std::fs::write(application.path().join("valuable.txt"), b"preserved").unwrap();
        let owner = open(application.path());
        let cache = owner.runtime_cache().unwrap();
        owner.fence_interrupted_launch();
        cache.settle().unwrap();
        drop(cache);
        owner.try_preserve().unwrap();
        owner.try_preserve().unwrap();
        assert!(matches!(
            owner.take_reset_session(),
            Err(LibraryError::UnsettledLaunch)
        ));
        assert!(matches!(
            owner.revoke_application_root(),
            Err(LibraryError::UnsettledLaunch)
        ));
        assert!(matches!(
            owner.ensure_no_interrupted_launch(),
            Err(LibraryError::UnsettledLaunch)
        ));
        drop(owner);
        assert_eq!(
            std::fs::read(application.path().join("valuable.txt")).unwrap(),
            b"preserved"
        );
        let reopened = open(application.path());
        revoke(&reopened);
    }

    #[test]
    fn shutdown_settlement_keeps_long_lived_cache_pins_valid() {
        let application = temporary();
        let owner = open(application.path());
        let cache = owner.runtime_cache().unwrap();
        cache.settle().unwrap();
        owner.try_preserve().unwrap();
        assert!(matches!(
            owner.take_reset_session(),
            Err(LibraryError::RetirementPending)
        ));
        cache.settle().unwrap();
        drop(cache);
        owner.try_preserve().unwrap();
        let reopened = open(application.path());
        revoke(&reopened);
    }
}
