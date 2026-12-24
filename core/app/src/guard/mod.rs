//! Looks at every mod file once before any of its code can run: for Play, for test
//! starts and for launches that are prepared ahead. The player decides about a
//! file that looks dangerous and that nobody has published.

mod look;

pub use look::Sign;
use look::{Signs, look};

use crate::{
    content::catalog::ContentService,
    instances::model::InstanceId,
    launch::{mods::ModSet, tool::blocking},
    storage::{MetadataStore, Migration, StorageError},
};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::broadcast;

pub(crate) const MIGRATION: Migration = Migration {
    id: "looked_at_mods.v1",
    // A file is named by its revision, so a change to it makes it a new one.
    sql: "CREATE TABLE looked_at_mods (
        file TEXT PRIMARY KEY NOT NULL,
        signs TEXT NOT NULL
    ) STRICT;",
};

/// The player waits for this answer.
const ASKS: Duration = Duration::from_secs(5);

/// Mods that look dangerous, by their file. Nothing starts with them.
#[derive(Clone)]
pub(crate) struct Threat {
    pub(crate) instance: InstanceId,
    pub(crate) mods: ModSet,
    pub(crate) files: BTreeMap<String, Signs>,
}

#[derive(Clone)]
pub struct Guard {
    storage: Arc<MetadataStore>,
    content: ContentService,
    threats: broadcast::Sender<Threat>,
}

impl Guard {
    pub fn new(storage: Arc<MetadataStore>, content: ContentService) -> Self {
        Self {
            storage,
            content,
            threats: broadcast::Sender::new(16),
        }
    }

    pub(crate) fn threats(&self) -> broadcast::Receiver<Threat> {
        self.threats.subscribe()
    }

    /// Whether Java may read these mods. Only files that are new here take time.
    pub(crate) async fn admits(&self, instance: &InstanceId, mods: &ModSet) -> bool {
        let (this, new) = (self.clone(), mods.clone());
        let mut files = match blocking(move || this.look_at(&new)).await {
            Ok(files) => files,
            Err(error) => {
                // Whoever cannot read them here cannot start them either.
                tracing::warn!(kind = ?error.kind(), "The mods could not be looked at");
                return true;
            }
        };
        if files.is_empty() {
            return true;
        }
        for file in self.published(mods, files.keys().cloned().collect()).await {
            files.remove(&file);
        }
        if files.is_empty() {
            return true;
        }
        tracing::warn!(
            count = files.len(),
            "Mods that look dangerous wait for the player"
        );
        let _ = self.threats.send(Threat {
            instance: instance.clone(),
            mods: mods.clone(),
            files,
        });
        false
    }

    /// Whether every file of these is known and nobody has to decide about it.
    pub(crate) fn trusts(&self, mods: &ModSet) -> bool {
        self.look_at(mods).is_ok_and(|files| files.is_empty())
    }

    /// The files that show a sign.
    fn look_at(&self, mods: &ModSet) -> io::Result<BTreeMap<String, Signs>> {
        let known = self
            .storage
            .read::<HashMap<String, String>, StorageError>(|db| {
                let mut rows = db.prepare(
                    "SELECT file, signs FROM looked_at_mods
                 WHERE file IN (SELECT value FROM json_each(?1))",
                )?;
                let revisions = serde_json::to_string(&mods.files().values().collect::<Vec<_>>());
                let rows = rows.query_map([revisions.unwrap_or_default()], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            });
        let known = known.unwrap_or_default();
        let folder = mods.directory()?;
        let new = mods.files().iter();
        let new = Mutex::new(new.filter(|(_, revision)| !known.contains_key(*revision)));
        let next = || new.lock().unwrap_or_else(PoisonError::into_inner).next();
        let seen = Mutex::new(Vec::new());
        let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get().min(4));
        std::thread::scope(|scope| {
            for _ in 0..cores {
                scope.spawn(|| {
                    while let Some((file, revision)) = next() {
                        let Ok(bytes) = std::fs::read(folder.join(file)) else {
                            continue;
                        };
                        let signs = look(&bytes);
                        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                        seen.push((revision.clone(), signs));
                    }
                });
            }
        });
        let mut signs: HashMap<_, Signs> = known
            .into_iter()
            .map(|(file, signs)| (file, serde_json::from_str(&signs).unwrap_or_default()))
            .collect();
        let seen = seen.into_inner().unwrap_or_else(PoisonError::into_inner);
        if !seen.is_empty() {
            self.remember(&seen);
        }
        signs.extend(seen);
        let files = mods.files().iter();
        Ok(files
            .filter_map(|(file, revision)| Some((file.clone(), signs.get(revision)?.clone())))
            .filter(|(_, signs)| !signs.is_empty())
            .collect())
    }

    fn remember(&self, seen: &[(String, Signs)]) {
        let stored = self.storage.execute(
            "INSERT OR REPLACE INTO looked_at_mods(file, signs)
             SELECT value->>0, value->1 FROM json_each(?1)",
            [serde_json::to_string(seen).unwrap_or_default()],
        );
        if let Err(error) = stored {
            tracing::warn!(%error, "The next launch looks at these mods again");
        }
    }

    /// Those of the files that somebody has published on Modrinth, which looks at them as well.
    async fn published(&self, mods: &ModSet, files: Vec<String>) -> Vec<String> {
        let set = mods.clone();
        let hashes = blocking(move || {
            let folder = set.directory()?;
            let hash = |file: String| {
                let hash = Sha512::digest(std::fs::read(folder.join(&file))?);
                Ok((hex::encode(hash), file))
            };
            files
                .into_iter()
                .map(hash)
                .collect::<io::Result<HashMap<_, _>>>()
        });
        let Ok(mut hashes) = hashes.await else {
            return Vec::new();
        };
        let asked: Vec<_> = hashes.keys().cloned().collect();
        let known = tokio::time::timeout(ASKS, self.content.identify(&asked)).await;
        let Ok(Ok(known)) = known else {
            return Vec::new();
        };
        let files = known
            .keys()
            .filter_map(|hash| hashes.remove(hash))
            .collect();
        self.trust(mods, &files);
        files
    }

    /// Nobody asks about these files again until they change.
    pub(crate) fn trust<'a>(&self, mods: &ModSet, files: impl IntoIterator<Item = &'a String>) {
        let revisions = files.into_iter().filter_map(|file| mods.files().get(file));
        let rows: Vec<_> = revisions.map(|file| (file.clone(), Signs::new())).collect();
        self.remember(&rows);
    }
}
