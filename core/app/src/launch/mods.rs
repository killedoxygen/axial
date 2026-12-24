//! The mods of one game folder as one digest.

use crate::{
    files::{PortableName, ScopedDirectory},
    instances::model::Instance,
};
use sha2::{Digest, Sha256};
use std::{io, path::PathBuf};

#[derive(Clone)]
pub(crate) struct ModSet {
    game: ScopedDirectory,
    digest: [u8; 32],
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

    pub(crate) fn observe(game: &ScopedDirectory) -> io::Result<Self> {
        let name = PortableName::new_exact("mods")
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut digest = Sha256::new();
        match game.open_directory(&name) {
            Ok(dir) => dir.walk(4096, &mut |path, dir, name| {
                digest.update((path.len() as u64).to_le_bytes());
                digest.update(path.as_bytes());
                digest.update(dir.open_file(name)?.revision()?.observation().witness()?);
                Ok(())
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(Self {
            game: game.clone(),
            digest: digest.finalize().into(),
        })
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn directory(&self) -> io::Result<PathBuf> {
        Ok(self.game.read_projection()?.join("mods"))
    }

    pub(crate) fn valid(&self) -> bool {
        Self::observe(&self.game).is_ok_and(|set| set.digest == self.digest)
    }
}
