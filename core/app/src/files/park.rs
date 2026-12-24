use super::{PortableName, Retained, ScopedDirectory, invalid, leaf};
use std::io;

/// An exact source handle and a free destination, without any filesystem effect.
/// The domain journal records both names first, and recovery finds them again.
#[must_use = "record the operation before executing the park plan"]
#[derive(Debug)]
pub(crate) struct DirectoryParkPlan {
    source: ScopedDirectory,
    park_name: PortableName,
}

impl DirectoryParkPlan {
    pub(crate) fn execute(self) -> Retained<axial_fs::DirectoryParkOutcome> {
        Retained::new(
            self.source.directory.park_as(leaf(&self.park_name)),
            self.source.pin,
        )
    }
}

#[must_use = "a recovered park must be restored, cleaned up, or visibly preserved"]
#[derive(Debug)]
pub(crate) enum RecoveredDirectoryPark {
    Original,
    Parked(Retained<axial_fs::ParkedDirectory>),
    Missing,
    Conflict,
}

impl ScopedDirectory {
    pub(crate) fn plan_park(
        &self,
        source_name: &PortableName,
        park_name: &PortableName,
    ) -> io::Result<DirectoryParkPlan> {
        self.require_absent(park_name)?;
        Ok(DirectoryParkPlan {
            source: self.open_directory(source_name)?,
            park_name: park_name.clone(),
        })
    }

    pub(crate) fn recover_park(
        &self,
        source_name: &PortableName,
        park_name: &PortableName,
    ) -> io::Result<RecoveredDirectoryPark> {
        let source = self.directory_position(source_name)?;
        let parked = self.directory_position(park_name)?;
        match (source, parked) {
            (Position::Directory(_), Position::Missing) => Ok(RecoveredDirectoryPark::Original),
            (Position::Missing, Position::Directory(parked)) => {
                let revision = parked.revision()?;
                let parked = self.directory.admit_existing_directory_park(
                    &leaf(source_name),
                    parked.directory,
                    &revision,
                )?;
                Ok(RecoveredDirectoryPark::Parked(Retained::new(
                    parked,
                    self.pin.clone(),
                )))
            }
            (Position::Missing, Position::Missing) => Ok(RecoveredDirectoryPark::Missing),
            _ => Ok(RecoveredDirectoryPark::Conflict),
        }
    }

    fn require_absent(&self, name: &PortableName) -> io::Result<()> {
        let listing = self.entries(axial_fs::MAX_DIRECTORY_LIST_ENTRIES)?;
        if listing.state() != axial_fs::DirectoryListingState::Complete {
            return Err(invalid("directory namespace exceeds its inspection bound"));
        }
        if listing
            .entries()
            .iter()
            .any(|entry| axial_fs::leaf_names_equivalent(entry.name(), leaf(name).as_os_str()))
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "directory park destination exists",
            ));
        }
        Ok(())
    }

    fn directory_position(&self, name: &PortableName) -> io::Result<Position> {
        // Listing also catches files, symlinks and portable aliases. Opening a
        // directory remains no-follow and independently checks its binding.
        let listing = self.entries(axial_fs::MAX_DIRECTORY_LIST_ENTRIES)?;
        if listing.state() != axial_fs::DirectoryListingState::Complete {
            return Err(invalid("directory namespace exceeds its inspection bound"));
        }
        let matching = listing
            .entries()
            .iter()
            .filter(|entry| axial_fs::leaf_names_equivalent(entry.name(), leaf(name).as_os_str()))
            .collect::<Vec<_>>();
        match matching.as_slice() {
            [] => Ok(Position::Missing),
            [entry]
                if entry.utf8_name() == Some(name.as_str())
                    && entry.kind() == axial_fs::EntryKind::Directory =>
            {
                self.open_directory(name).map(Position::Directory)
            }
            _ => Ok(Position::Conflict),
        }
    }
}

enum Position {
    Missing,
    Directory(ScopedDirectory),
    Conflict,
}
