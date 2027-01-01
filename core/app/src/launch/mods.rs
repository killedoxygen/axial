//! The mods of one game folder that are switched on, each named by what tells its
//! file from any other.

use crate::{
    files::{PortableName, ScopedDirectory},
    instances::model::Instance,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io, path::PathBuf, time::SystemTime};

/// A mod folder with more in it is left alone.
const MAX_ENTRIES: usize = 4096;

#[derive(Clone)]
pub(crate) struct ModSet {
    game: ScopedDirectory,
    files: BTreeMap<String, String>,
}

impl ModSet {
    /// The mods that this launch loads, unless its game loads none.
    pub(super) async fn of(instance: &Instance, game: &ScopedDirectory) -> Option<Self> {
        if instance.loader_key == "vanilla" {
            return None;
        }
        let game = game.clone();
        tokio::task::spawn_blocking(move || Self::observe(&game).ok())
            .await
            .ok()?
    }

    /// How many mods this launch loads, by their names alone.
    pub(super) async fn count(instance: &Instance, game: &ScopedDirectory) -> usize {
        if instance.loader_key == "vanilla" {
            return 0;
        }
        let game = game.clone();
        let count = tokio::task::spawn_blocking(move || {
            let mut count = 0;
            Self::walk(&game, &mut |path, _, _| {
                count += usize::from(path.ends_with(".jar"));
                Ok(())
            })
            .map(|()| count)
        });
        count.await.ok().and_then(Result::ok).unwrap_or(0)
    }

    pub(crate) fn observe(game: &ScopedDirectory) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        Self::walk(game, &mut |path, dir, name| {
            let revision = dir.open_file(name)?.revision()?;
            files.insert(path.into(), hex::encode(revision.observation().witness()?));
            Ok(())
        })?;
        Ok(Self {
            game: game.clone(),
            files,
        })
    }

    /// Visits what is switched on in the mod folder.
    fn walk(
        game: &ScopedDirectory,
        visit: &mut dyn FnMut(&str, &ScopedDirectory, &PortableName) -> io::Result<()>,
    ) -> io::Result<()> {
        let name = PortableName::new_exact("mods")
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        match game.open_directory(&name) {
            Ok(dir) => dir.walk(MAX_ENTRIES, &mut |path, dir, name| {
                if path.ends_with(".disabled") {
                    return Ok(());
                }
                visit(path, dir, name)
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        for (path, revision) in &self.files {
            for part in [path, revision] {
                digest.update((part.len() as u64).to_le_bytes());
                digest.update(part);
            }
        }
        digest.finalize().into()
    }

    pub(crate) fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    pub(crate) fn game(&self) -> &ScopedDirectory {
        &self.game
    }

    pub(crate) fn directory(&self) -> io::Result<PathBuf> {
        Ok(self.game.read_projection()?.join("mods"))
    }

    pub(crate) fn valid(&self) -> bool {
        Self::observe(&self.game).is_ok_and(|set| set.files == self.files)
    }
}

/// The mods that are switched on, as their folder lists them with size and date. This opens no
/// file, so it can be compared again and again beside a game. It walks by itself because on Windows
/// only the folder's own listing gives size and date without opening each file.
#[derive(Clone)]
pub(crate) struct ModListing {
    game: ScopedDirectory,
    files: BTreeMap<PathBuf, (u64, SystemTime)>,
}

impl ModListing {
    pub(crate) fn of(game: &ScopedDirectory) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut folders = vec![game.read_projection()?.join("mods")];
        let mut budget = MAX_ENTRIES;
        while let Some(folder) = folders.pop() {
            let entries = match fs::read_dir(&folder) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                entries => entries?,
            };
            for entry in entries {
                let entry = entry?;
                let (name, kind) = (entry.file_name(), entry.file_type()?);
                let name = name.to_string_lossy();
                budget = budget.checked_sub(1).ok_or(io::ErrorKind::InvalidInput)?;
                if kind.is_dir() {
                    if !name.starts_with('.') {
                        folders.push(entry.path());
                    }
                } else if !kind.is_file() {
                    return Err(io::ErrorKind::InvalidInput.into());
                } else if name != ".DS_Store" && !name.ends_with(".disabled") {
                    let found = entry.metadata()?;
                    files.insert(entry.path(), (found.len(), found.modified()?));
                }
            }
        }
        Ok(Self {
            game: game.clone(),
            files,
        })
    }

    pub(crate) fn valid(&self) -> bool {
        Self::of(&self.game).is_ok_and(|now| now.files == self.files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibraryLifecycle;

    #[test]
    fn a_listing_holds_until_a_mod_that_is_on_changes() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let pin = LibraryLifecycle::open(&home).unwrap().admit().unwrap();
        let game = ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap();
        let mods = home.join("mods");
        fs::create_dir_all(mods.join("1.21.1")).unwrap();
        let (one, other) = (mods.join("one.jar"), mods.join("1.21.1/other.jar"));
        let off = mods.join("one.jar.disabled");
        fs::write(&one, b"one").unwrap();
        fs::write(&other, b"other").unwrap();
        fs::write(mods.join("off.jar.disabled"), b"off").unwrap();

        let listing = ModListing::of(&game).unwrap();
        fs::remove_file(mods.join("off.jar.disabled")).unwrap();
        fs::write(mods.join(".DS_Store"), b"Finder").unwrap();
        assert!(listing.valid());
        fs::rename(&one, &off).unwrap();
        assert!(!listing.valid());
        fs::rename(&off, &one).unwrap();
        assert!(listing.valid());

        let date = fs::metadata(&other).unwrap().modified().unwrap();
        fs::write(&other, b"swapped").unwrap();
        fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(date)
            .unwrap();
        assert!(!listing.valid());
        let listing = ModListing::of(&game).unwrap();
        fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(date + std::time::Duration::from_secs(2))
            .unwrap();
        assert!(!listing.valid());
        fs::remove_dir_all(&mods).unwrap();
        assert!(!listing.valid());
    }
}
