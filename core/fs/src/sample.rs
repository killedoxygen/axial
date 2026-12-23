use super::*;

/// A folder of a tree that another process may be changing. Nothing in it is
/// bound: what disappears during a sample is left out instead of refused, so a
/// sample measures a tree and proves nothing about it.
pub struct LiveDirectory {
    handle: platform::DirectoryHandle,
}

impl_redacted_debug!(LiveDirectory);

impl Directory {
    /// Starts a sample here. The caller validates this directory again at its end.
    pub fn sample(&self) -> io::Result<LiveDirectory> {
        let authority = self.authority()?;
        let operation = authority.enter_observation()?;
        self.validate(&operation)?;
        platform::clone_directory_handle(self.inner.handle()).map(|handle| LiveDirectory { handle })
    }
}

impl LiveDirectory {
    /// Lists at most `limit` entries, and none once the folder is removed.
    pub fn entries(&self, limit: usize) -> io::Result<Vec<(OsString, EntryKind)>> {
        match platform::entries(&self.handle, limit) {
            Ok(listing) => Ok(listing.entries),
            Err(_) if platform::directory_removed(&self.handle)? => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// The size of a single-link regular file, or `None` once it is removed.
    pub fn file_size(&self, name: &OsStr) -> io::Result<Option<u64>> {
        platform::sample_file_size(&self.handle, name)
    }

    /// Opens a child folder, or returns `None` once it is removed.
    pub fn directory(&self, name: &OsStr) -> io::Result<Option<Self>> {
        match platform::open_directory(&self.handle, name) {
            Ok((handle, _)) => Ok(Some(Self { handle })),
            Err(error) if platform::entry_removed(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
