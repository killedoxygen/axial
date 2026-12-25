use crate::managed::fs::ManagedLibraryOperation;
use crate::managed::publication::{ManagedPublicationError, ManagedRootPublicationReadLease};
use std::io;

/// No version is published into the library while this is held.
pub struct VersionBundleReadGuard {
    operation: ManagedLibraryOperation,
    lease: ManagedRootPublicationReadLease,
}

impl VersionBundleReadGuard {
    pub fn acquire(operation: &ManagedLibraryOperation) -> io::Result<Self> {
        operation.revalidate()?;
        let operation = operation.clone();
        let root = operation.managed_directory().map_err(io::Error::other)?;
        let lease =
            ManagedRootPublicationReadLease::acquire(root).map_err(publication_read_error)?;
        Ok(Self { operation, lease })
    }

    pub fn revalidate(&self) -> io::Result<()> {
        self.operation.revalidate()?;
        self.lease.revalidate().map_err(publication_read_error)
    }
}

fn publication_read_error(error: ManagedPublicationError) -> io::Error {
    match error {
        ManagedPublicationError::ReadBusy => io::Error::new(io::ErrorKind::WouldBlock, error),
        error => io::Error::other(error),
    }
}
