//! The profile folder, open in one Axial at a time, and the pins that keep it
//! in use.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use axial_fs::{
    AbsoluteDirectoryOutsideRootAdmission, Directory, FileTrouble, RootRevokeOutcome, RootSession,
    RootSessionAcquireOutcome, RootSessionError,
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

/// Why the profile folder could not be opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum OpenError {
    #[error("Axial is already open, but it doesn't answer. End it, then open it again.")]
    InUse,
    #[error("Axial couldn't open its folder. {0}")]
    Files(FileTrouble),
}

#[derive(Clone)]
pub struct LibraryLifecycle {
    root: Arc<Root>,
}

struct Root {
    id: LibraryId,
    path: PathBuf,
    managed: Mutex<Option<ManagedLibraryRoot>>,
    /// Only dropping takes it.
    session: Option<RootSession>,
}

/// Keeps the profile folder in use. Cloning retains the same root.
#[derive(Clone)]
pub struct GenerationPin {
    root: Arc<Root>,
}

impl Root {
    fn session(&self) -> io::Result<&RootSession> {
        let session = self.session.as_ref().expect("the folder is open");
        // Retained handles alone do not establish that the configured root
        // still names the admitted object.
        session.validate_reset_preflight()?;
        Ok(session)
    }
}

impl Drop for Root {
    /// Lets the next Axial open the folder. What cannot be settled now is left
    /// to the next start.
    fn drop(&mut self) {
        let managed = self.managed.get_mut().ok().and_then(Option::take);
        let settled = managed.as_ref().is_none_or(|root| root.settle().is_ok());
        let session = self.session.take();
        if !settled {
            return std::mem::forget((managed, session));
        }
        drop(managed);
        if let Some(outcome) = session.map(RootSession::revoke)
            && !matches!(outcome, RootRevokeOutcome::Revoked)
        {
            std::mem::forget(outcome);
        }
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
        self.root.session()?.root()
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
        let session = self.root.session()?;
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
            .finish_non_exhaustive()
    }
}

impl LibraryLifecycle {
    /// With a new identity, for tests.
    pub fn open(path: &Path) -> Result<Self, OpenError> {
        Self::open_with_id(path, LibraryId::new())
    }

    pub fn open_with_id(path: &Path, id: LibraryId) -> Result<Self, OpenError> {
        let error = match RootSession::acquire(path) {
            RootSessionAcquireOutcome::Acquired(session) => {
                return Ok(Self {
                    root: Arc::new(Root {
                        id,
                        path: path.to_path_buf(),
                        managed: Mutex::new(None),
                        session: Some(session),
                    }),
                });
            }
            RootSessionAcquireOutcome::NoEffect(error) => OpenError::from(&error),
            RootSessionAcquireOutcome::AppliedUnverified(half_open) => {
                let error = OpenError::from(half_open.error());
                // The end of this process releases what it still holds.
                std::mem::forget(half_open);
                error
            }
        };
        Err(error)
    }

    pub fn admit(&self) -> io::Result<GenerationPin> {
        let pin = GenerationPin {
            root: Arc::clone(&self.root),
        };
        pin.revalidate()?;
        Ok(pin)
    }

    /// Construct once in composition and share clones.
    pub fn runtime_cache(&self) -> io::Result<axial_minecraft::runtime::ManagedRuntimeCache> {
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

    /// Deletes the folders that an exit left on their way out, and unfinished
    /// backups. Blocking I/O for startup, before anything else removes folders.
    pub fn finish_removals(&self) -> io::Result<()> {
        let root = self.admit()?.read_projection()?;
        let mut parents = vec![
            root.join("runtime"),
            root.join("compiled"),
            root.join("cache/natives"),
            root.join(".axial-publication"),
        ];
        for instance in subfolders(&root.join("instances")) {
            parents.push(instance.join("saves"));
            parents.push(instance.join("backups/worlds"));
            parents.push(instance);
        }
        let mut result = Ok(());
        for folder in parents.iter().flat_map(|parent| subfolders(parent)) {
            let is_leaving = folder
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(axial_fs::PARKED_DIRECTORY_PREFIX));
            if is_leaving && let Err(error) = std::fs::remove_dir_all(folder) {
                result = Err(error);
            }
        }
        result
    }
}

impl From<&RootSessionError> for OpenError {
    fn from(error: &RootSessionError) -> Self {
        let error = match error {
            RootSessionError::Busy => return Self::InUse,
            RootSessionError::ProcessImage(error)
            | RootSessionError::Create(error)
            | RootSessionError::Open(error)
            | RootSessionError::Lease(error) => error,
        };
        tracing::error!(kind = ?error.kind(), code = ?error.raw_os_error(), "The profile folder could not be opened");
        Self::Files(error.into())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary() -> tempfile::TempDir {
        tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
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
            "instances/one/backups/worlds",
        ];
        for parent in parents {
            for name in [".axial-dir-park-0a1b/inner", "stays"] {
                std::fs::create_dir_all(folder(parent).join(name)).unwrap();
                std::fs::write(folder(parent).join(name).join("file"), b"content").unwrap();
            }
        }
        LibraryLifecycle::open(profile.path())
            .unwrap()
            .finish_removals()
            .unwrap();
        for parent in parents {
            assert!(!folder(parent).join(".axial-dir-park-0a1b").exists());
            assert!(folder(parent).join("stays/file").exists());
        }
    }

    #[test]
    fn the_folder_is_free_for_the_next_axial_once_nothing_here_uses_it() {
        let profile = temporary();
        let first = LibraryLifecycle::open(profile.path()).unwrap();
        let cache = first.runtime_cache().unwrap();
        drop(first);
        assert_eq!(
            LibraryLifecycle::open(profile.path()).unwrap_err(),
            OpenError::InUse
        );
        drop(cache);
        LibraryLifecycle::open(profile.path()).unwrap();
    }
}
