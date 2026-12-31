//! Looks at every mod file once before any of its code can run: for Play, for test
//! starts and for launches that are prepared ahead. The player decides about a
//! file that looks dangerous and that nobody has published.

mod look;
mod origin;

pub use look::Sign;
use look::{Signs, look};
pub(crate) use origin::site_of;

use crate::{
    content::{
        catalog::ContentService,
        install::recorded,
        model::ProviderId,
        provenance::{ContentManifest, ManifestEntry},
    },
    instances::model::InstanceId,
    launch::{
        mods::ModSet,
        tool::{blocking, several},
    },
    storage::{MetadataStore, Migration, StorageError},
};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::Arc,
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
        let new: Vec<_> = new
            .filter(|(_, revision)| !known.contains_key(*revision))
            .collect();
        let record = match new.is_empty() {
            true => ContentManifest::default(),
            false => recorded(&mods.game().read_projection()?).unwrap_or_default(),
        };
        let seen = several(new, |(file, revision)| {
            let bytes = std::fs::read(folder.join(file)).ok()?;
            let mut signs = look(&bytes);
            // Whatever spreads from mod to mod makes them larger.
            let mut entries = record.entries().iter();
            let entry = entries.find(|entry| {
                let name = entry.managed_filename();
                name.is_some_and(|name| name.as_str() == file)
            });
            let size = entry.and_then(ManifestEntry::size);
            if size.is_some_and(|size| size != bytes.len() as u64) {
                signs.insert(Sign::Changed, file.clone());
            }
            Some((revision.clone(), signs))
        });
        let seen: Vec<_> = seen.into_iter().flatten().collect();
        let mut signs: HashMap<_, Signs> = known
            .into_iter()
            .map(|(file, signs)| (file, serde_json::from_str(&signs).unwrap_or_default()))
            .collect();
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

    /// Those of the files that come from Modrinth or CurseForge, which look at them as well.
    async fn published(&self, mods: &ModSet, files: Vec<String>) -> Vec<String> {
        let set = mods.clone();
        let read = blocking(move || {
            let folder = set.directory()?;
            let hash = |file: String| {
                let hash = Sha512::digest(std::fs::read(folder.join(&file))?);
                Ok((hex::encode(hash), file))
            };
            let hashes = files.into_iter().map(hash);
            let hashes = hashes.collect::<io::Result<HashMap<_, _>>>()?;
            Ok((
                hashes,
                recorded(&set.game().read_projection()?).unwrap_or_default(),
            ))
        });
        let Ok((mut hashes, record)) = read.await else {
            return Vec::new();
        };
        // Axial notes what it has downloaded from there itself. A pack can bring
        // files that nobody has published on their own.
        let from_there = record.entries().iter();
        let from_there = from_there.filter(|entry| entry.provider() == ProviderId::Modrinth);
        let mut files: Vec<_> = from_there
            .flat_map(|entry| {
                let pack = entry.pack_installation().into_iter();
                let pack = pack.flat_map(|pack| &pack.files);
                let pack = pack.map(|file| file.sha512.as_str());
                entry.sha512().into_iter().chain(pack)
            })
            .filter_map(|hash| hashes.remove(hash))
            .collect();
        let asked: Vec<_> = hashes.keys().cloned().collect();
        if !asked.is_empty()
            && let Ok(Ok(known)) = tokio::time::timeout(ASKS, self.content.identify(&asked)).await
        {
            files.extend(known.keys().filter_map(|hash| hashes.remove(hash)));
        }
        let folder = mods.directory().unwrap_or_default();
        files.extend(hashes.into_values().filter(|file| {
            site_of(&folder.join(file)).is_some_and(|site| site.ends_with(".forgecdn.net"))
        }));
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        content::{
            model::{CanonicalId, ContentKind},
            provenance::{
                MANIFEST_FILE, ManagedContentFileName, PackInstallation, PackInstalledFile,
            },
        },
        faults::pack::tests::jar,
        files::ScopedDirectory,
        library::LibraryLifecycle,
    };
    use std::{fs, path::Path};

    fn game(home: &Path) -> ScopedDirectory {
        let library = LibraryLifecycle::open(home).unwrap();
        let pin = library.admit().unwrap();
        fs::create_dir(home.join("mods")).unwrap();
        ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap()
    }

    /// One that remembers nothing yet and that nobody answers, like without a network.
    fn guard() -> Guard {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        Guard::new(storage, ContentService::at("http://127.0.0.1:9/"))
    }

    pub(crate) fn bad(more: &[u8]) -> Vec<u8> {
        let hook = "https://discord.com/api/webhooks/123456789012345678/abc";
        let class = look::tests::class(&[hook], &[], &[]);
        jar(&[("a/Fake.class", &class), ("a/more", more)])
    }

    #[tokio::test]
    async fn what_a_pack_from_modrinth_brings_is_known_until_it_changes() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let game = game(&home);
        let id = InstanceId::new();
        let mods = || ModSet::observe(&game).unwrap();
        let file = bad(b"");
        for (provider, is_known) in [(ProviderId::Modrinth, true), (ProviderId::Local, false)] {
            fs::write(home.join("mods/bad.jar"), &file).unwrap();
            let pack = CanonicalId::for_project(provider, "pack");
            let entry = ManifestEntry::provenance(pack, provider, "pack".into(), "v1".into(), None);
            let mut entry = entry.unwrap();
            let files = vec![PackInstalledFile {
                path: "mods/bad.jar".into(),
                size: file.len() as u64,
                sha512: hex::encode(Sha512::digest(&file)),
            }];
            let fingerprint = "0".repeat(64);
            let installation = PackInstallation { fingerprint, files };
            entry.record_pack_installation(installation).unwrap();
            let mut manifest = ContentManifest::default();
            manifest.try_upsert(entry).unwrap();
            fs::write(home.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
            let guard = guard();
            assert_eq!(guard.admits(&id, &mods()).await, is_known);
            fs::write(home.join("mods/bad.jar"), bad(b"changed")).unwrap();
            assert!(!guard.admits(&id, &mods()).await);
        }
    }

    #[tokio::test]
    async fn a_dangerous_mod_waits_for_the_player_until_it_is_off_or_known() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let game = game(&home);
        let id = InstanceId::new();
        let mods = || ModSet::observe(&game).unwrap();
        let bad = bad(b"");
        let (on, off) = (
            home.join("mods/bad.jar"),
            home.join("mods/bad.jar.disabled"),
        );
        fs::write(&on, &bad).unwrap();

        let first = guard();
        let mut threats = first.threats();
        assert!(!first.admits(&id, &mods()).await);
        assert!(threats.try_recv().unwrap().files.contains_key("bad.jar"));
        fs::rename(&on, &off).unwrap();
        assert!(first.admits(&id, &mods()).await);
        fs::rename(&off, &on).unwrap();
        assert!(!first.admits(&id, &mods()).await);
        first.trust(&mods(), [&"bad.jar".to_owned()]);
        assert!(first.admits(&id, &mods()).await);

        // Axial has downloaded it from there itself.
        let mut manifest = ContentManifest::default();
        let entry = ManifestEntry::managed_file(
            CanonicalId::for_project(ProviderId::Modrinth, "bad"),
            ProviderId::Modrinth,
            "bad".into(),
            "v1".into(),
            ContentKind::Mod,
            ManagedContentFileName::new_exact("bad.jar").unwrap(),
            Some(hex::encode(Sha512::digest(&bad))),
            Some(bad.len() as u64),
            vec![],
            None,
        );
        manifest.try_upsert(entry.unwrap()).unwrap();
        let second = guard();
        assert!(!second.admits(&id, &mods()).await);
        fs::write(home.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
        assert!(second.admits(&id, &mods()).await);
        // Something has added to it since.
        let file = jar(&[("a/B.class", b"harmless"), ("a/C.class", b"more")]);
        fs::write(&on, file).unwrap();
        let mut threats = second.threats();
        assert!(!second.admits(&id, &mods()).await);
        let signs = &threats.try_recv().unwrap().files["bad.jar"];
        assert_eq!(signs.keys().collect::<Vec<_>>(), [&Sign::Changed]);
    }
}
