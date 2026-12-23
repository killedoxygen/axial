use super::*;

/// A file that is only read, to copy it. Other launchers may give one file
/// several names (hard links), so whoever writes, moves or deletes it changes
/// more than this name stands for. That is why this type can do none of it, and
/// `FileCapability` refuses such a file.
pub struct SourceFile {
    pub(crate) handle: File,
    identity: platform::Identity,
    parent: Directory,
    name: LeafName,
}

impl_redacted_debug!(SourceFile);

impl Directory {
    pub fn open_source(&self, name: &LeafName) -> io::Result<SourceFile> {
        let authority = self.authority()?;
        let operation = authority.enter_observation()?;
        self.validate(&operation)?;
        authority.ensure_leaf_readable(&operation, self, name)?;
        let (handle, identity) = platform::open_source_file(self.inner.handle(), name.as_os_str())?;
        let source = SourceFile {
            handle,
            identity,
            parent: self.clone(),
            name: name.clone(),
        };
        source.state(&operation)?;
        Ok(source)
    }
}

impl SourceFile {
    pub fn revision(&self) -> io::Result<FileRevision> {
        let authority = self.parent.authority()?;
        let operation = authority.enter_observation()?;
        let (size, stamp) = self.state(&operation)?;
        Ok(FileRevision {
            authority: Arc::downgrade(&authority),
            identity: self.identity,
            size,
            stamp,
        })
    }

    pub fn validate_revision(&self, expected: &FileRevision) -> io::Result<()> {
        let now = self.revision()?;
        if Weak::ptr_eq(&now.authority, &expected.authority)
            && now.identity == expected.identity
            && (now.size, now.stamp) == (expected.size, expected.stamp)
        {
            Ok(())
        } else {
            Err(identity_changed("copy source changed"))
        }
    }

    pub fn reader(&self, max_bytes: u64) -> io::Result<FileReader<'_>> {
        let authority = self.parent.authority()?;
        let operation = authority.enter_observation()?;
        self.state(&operation)?;
        Ok(FileReader {
            handle: &self.handle,
            binding: ReaderBinding::Source(self),
            operation,
            position: 0,
            max_bytes,
        })
    }

    pub fn read_bounded(&self, max_bytes: u64) -> io::Result<Vec<u8>> {
        self.reader(max_bytes)?.read_whole()
    }

    /// The size and dates, while the name still leads to this file.
    pub(crate) fn state(
        &self,
        operation: &CapabilityOperation,
    ) -> io::Result<(u64, platform::FileStamp)> {
        self.parent.validate(operation)?;
        let (identity, state) = platform::source_file_state(&self.handle)?;
        if identity != self.identity
            || platform::file_binding_state(
                self.parent.inner.handle(),
                self.name.as_os_str(),
                identity,
            )? != platform::BindingState::Exact
        {
            return Err(identity_changed("copy source changed binding"));
        }
        Ok(state)
    }
}
