//! The mods of one game folder that are switched on, each named by what tells its
//! file from any other.

use crate::{
    files::{PortableName, ScopedDirectory},
    instances::model::Instance,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io, path::PathBuf};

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
            Ok(dir) => dir.walk(4096, &mut |path, dir, name| {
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
