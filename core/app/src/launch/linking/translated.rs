//! Mods of another loader that a mod translated for this one. It names some classes at random,
//! so a second translation of the same mod has other classes than the first.

use crate::{
    files::{ScopedDirectory, ScopedPath},
    launch::mods::ModSet,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io};

pub(super) const FOLDER: &str = "mods/.connector";

/// A preparation translated a mod that the game does not have yet. The game would do the same
/// with other names. Once it did, the next preparation finds all of it.
#[derive(Debug, thiserror::Error)]
#[error("the next start translates a mod first")]
pub(super) struct Untranslated;

pub(in crate::launch) fn waits_for_start(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|error| error.is::<Untranslated>())
}

/// Tells these mods and their translations from any others. Nothing without translations.
pub(in crate::launch) fn translations(mods: &ModSet, game: &ScopedDirectory) -> Option<[u8; 32]> {
    let there = Translated::of(game)
        .ok()
        .filter(|there| !there.0.is_empty())?;
    let mut digest = Sha256::new_with_prefix(mods.digest());
    digest.update(serde_json::to_vec(&there).ok()?);
    Some(digest.finalize().into())
}

/// Each file with what tells it from any other, like the mods themselves.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub(super) struct Translated(BTreeMap<String, String>);

impl Translated {
    pub(super) fn of(game: &ScopedDirectory) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        if let Some(folder) = folder(game)? {
            folder.walk(4096, &mut |path, folder, name| {
                let revision = folder.open_file(name)?.revision()?;
                files.insert(path.into(), hex::encode(revision.observation().witness()?));
                Ok(())
            })?;
        }
        Ok(Self(files))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(super) fn folder(game: &ScopedDirectory) -> io::Result<Option<ScopedDirectory>> {
    let path = ScopedPath::new_exact(FOLDER).map_err(|_| super::refused())?;
    match game.directory(&path) {
        Ok(folder) => Ok(Some(folder)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
