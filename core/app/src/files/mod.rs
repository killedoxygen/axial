//! Private adapters around the retained capability filesystem.
//!
//! A spelling is never authority. Entry access starts from a generation-pinned
//! directory and the leaf implementation validates handles, ancestry and names.

pub(crate) use axial_minecraft::portable_path::{
    PortableFileName as PortableName, PortableRelativePath as ScopedPath,
};

use crate::library::GenerationPin;
use axial_fs::{Directory, DirectoryRevision, FileCapability, FileRevision, LeafName};
use std::io;

#[derive(Clone, Debug)]
pub(crate) struct ScopedDirectory {
    directory: Directory,
    pin: GenerationPin,
}

impl ScopedDirectory {
    /// Only lifecycle/feature owners may pair an already admitted capability
    /// with its pin. This constructor does not open or infer a root from a path.
    pub(crate) fn from_admitted(directory: Directory, pin: GenerationPin) -> io::Result<Self> {
        pin.revalidate()?;
        directory.validate_within(&pin.directory()?)?;
        Ok(Self { directory, pin })
    }

    pub(crate) fn pin(&self) -> &GenerationPin {
        &self.pin
    }

    pub(crate) fn revalidate(&self) -> io::Result<()> {
        self.pin.revalidate()?;
        self.directory.identity().map(|_| ())
    }

    pub(crate) fn read_projection(&self) -> io::Result<std::path::PathBuf> {
        self.revalidate()?;
        let root = self.pin.files()?;
        self.directory
            .project_from(&root.directory, &self.pin.read_projection()?)
    }

    pub(crate) fn revision(&self) -> io::Result<DirectoryRevision> {
        self.directory.revision()
    }
    pub(crate) fn validate_revision(&self, revision: &DirectoryRevision) -> io::Result<()> {
        self.directory.validate_revision(revision)
    }

    pub(crate) fn entries(&self, limit: usize) -> io::Result<axial_fs::DirectoryListing> {
        self.revalidate()?;
        self.directory.entries(limit)
    }

    pub(crate) fn open_directory(&self, name: &PortableName) -> io::Result<Self> {
        Self::from_admitted(
            self.directory.open_directory(&leaf(name))?,
            self.pin.clone(),
        )
    }

    pub(crate) fn directory(&self, path: &ScopedPath) -> io::Result<Self> {
        let mut directory = self.clone();
        for component in path.as_str().split('/') {
            directory = directory.open_directory(
                &PortableName::new_exact(component)
                    .map_err(|_| invalid("scoped path contains an invalid name"))?,
            )?;
        }
        Ok(directory)
    }

    pub(crate) fn open_file(&self, name: &PortableName) -> io::Result<ScopedFile> {
        ScopedFile::from_admitted(self.directory.open_file(&leaf(name))?, &self.pin)
    }

    /// Visits every file below this directory in name order, with its path from
    /// here. Folders whose name starts with a dot are private to their owner.
    pub(crate) fn walk(
        &self,
        limit: usize,
        visit: &mut dyn FnMut(&str, &Self, &PortableName) -> io::Result<()>,
    ) -> io::Result<()> {
        self.walk_from("", &mut { limit }, 0, visit)
    }

    fn walk_from(
        &self,
        prefix: &str,
        budget: &mut usize,
        depth: usize,
        visit: &mut dyn FnMut(&str, &Self, &PortableName) -> io::Result<()>,
    ) -> io::Result<()> {
        let revision = self.revision()?;
        let listing = self.entries((*budget).min(axial_fs::MAX_DIRECTORY_LIST_ENTRIES))?;
        let complete = listing.state() == axial_fs::DirectoryListingState::Complete;
        let mut entries = listing.into_entries();
        if !complete || depth > 32 {
            return Err(invalid("folder holds too many entries"));
        }
        *budget -= entries.len();
        entries.sort_unstable_by(|a, b| a.name().cmp(b.name()));
        for entry in entries {
            let name = entry
                .utf8_name()
                .ok_or_else(|| invalid("folder holds a name that is not text"))?;
            let folder = entry.kind() == axial_fs::EntryKind::Directory;
            if name == ".DS_Store" || folder && name.starts_with('.') {
                continue;
            }
            let path = format!("{prefix}{name}");
            let name = PortableName::new_exact(name)
                .map_err(|_| invalid("folder holds a name that is not portable"))?;
            match entry.kind() {
                axial_fs::EntryKind::File => visit(&path, self, &name)?,
                axial_fs::EntryKind::Directory => {
                    self.open_directory(&name)?.walk_from(
                        &format!("{path}/"),
                        budget,
                        depth + 1,
                        visit,
                    )?;
                }
                _ => return Err(invalid("folder holds a link")),
            }
        }
        self.validate_revision(&revision)
    }
}

#[derive(Debug)]
pub(crate) struct ScopedFile {
    file: FileCapability,
}

impl ScopedFile {
    pub(crate) fn from_admitted(file: FileCapability, pin: &GenerationPin) -> io::Result<Self> {
        pin.revalidate()?;
        file.validate_within(&pin.directory()?)?;
        Ok(Self { file })
    }

    pub(crate) fn revision(&self) -> io::Result<FileRevision> {
        self.file.revision()
    }
    pub(crate) fn validate_revision(&self, revision: &FileRevision) -> io::Result<()> {
        self.file.validate_revision(revision)
    }
    pub(crate) fn read_bounded(&self, max_bytes: u64) -> io::Result<Vec<u8>> {
        self.file.read_bounded(max_bytes)
    }
}

fn leaf(name: &PortableName) -> LeafName {
    LeafName::new(name.as_str()).expect("portable names are valid capability leaves")
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests;
