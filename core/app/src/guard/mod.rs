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
    files::ScopedDirectory,
    instances::model::InstanceId,
    launch::{
        mods::ModSet,
        tool::{blocking, several},
    },
    storage::{MetadataStore, Migration, StorageError},
};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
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

    /// Whether Java may read these mods, or an error if one can't be read here. Only files that
    /// are new here take time.
    pub(crate) async fn admits(&self, instance: &InstanceId, mods: &ModSet) -> io::Result<bool> {
        let (this, new) = (self.clone(), mods.clone());
        let mut files = blocking(move || this.look_at(&new)).await?;
        if files.is_empty() {
            return Ok(true);
        }
        let folder = mods.directory()?;
        let asked = files.keys();
        let asked = asked.map(|file| (folder.join(file), mods.files()[file].clone()));
        let game = mods.game().read_projection()?;
        let published = self.published(game, asked.collect()).await;
        files.retain(|file, _| !published.contains(&mods.files()[file]));
        if files.is_empty() {
            return Ok(true);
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
        Ok(false)
    }

    /// The same for mods without a `ModSet`, because their folder holds a link or a name that
    /// not every system allows. Java loads them all the same.
    pub(crate) async fn admits_unlisted(&self, game: &ScopedDirectory) -> io::Result<bool> {
        let (this, game) = (self.clone(), game.read_projection()?);
        let folder = game.clone();
        let files = blocking(move || {
            let files = several(every_file(folder.join("mods"))?, |file| {
                let revision = axial_fs::revision(&fs::canonicalize(&file)?)?;
                Ok((file, hex::encode(revision)))
            });
            let mut files = files.into_iter().collect::<io::Result<Vec<_>>>()?;
            let signs = this.signs(&folder, &files)?;
            files
                .retain(|(_, revision)| signs.get(revision).is_some_and(|signs| !signs.is_empty()));
            Ok(files)
        });
        let files = files.await?;
        if files.is_empty() {
            return Ok(true);
        }
        let published = self.published(game, files.clone()).await;
        Ok(files
            .iter()
            .all(|(_, revision)| published.contains(revision)))
    }

    pub(crate) fn trusts(&self, mods: &ModSet) -> bool {
        self.look_at(mods).is_ok_and(|files| files.is_empty())
    }

    /// The files that show a sign.
    fn look_at(&self, mods: &ModSet) -> io::Result<BTreeMap<String, Signs>> {
        let folder = mods.directory()?;
        let files = mods.files().iter();
        let files: Vec<_> = files
            .map(|(file, revision)| (folder.join(file), revision.clone()))
            .collect();
        let signs = self.signs(&mods.game().read_projection()?, &files)?;
        let files = mods.files().iter();
        Ok(files
            .filter_map(|(file, revision)| Some((file.clone(), signs.get(revision)?.clone())))
            .filter(|(_, signs)| !signs.is_empty())
            .collect())
    }

    /// What these files of a game folder show, by their revisions. Only new ones are read.
    fn signs(
        &self,
        game: &Path,
        files: &[(PathBuf, String)],
    ) -> io::Result<HashMap<String, Signs>> {
        let known = self
            .storage
            .read::<HashMap<String, String>, StorageError>(|db| {
                let mut rows = db.prepare(
                    "SELECT file, signs FROM looked_at_mods
                 WHERE file IN (SELECT value FROM json_each(?1))",
                )?;
                let revisions = serde_json::to_string(
                    &files
                        .iter()
                        .map(|(_, revision)| revision)
                        .collect::<Vec<_>>(),
                );
                let rows = rows.query_map([revisions.unwrap_or_default()], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            });
        // Another version may have written what this one can't read. It looks at that again.
        let known = known.unwrap_or_default().into_iter();
        let known =
            known.filter_map(|(file, signs)| Some((file, serde_json::from_str(&signs).ok()?)));
        let mut signs: HashMap<_, Signs> = known.collect();
        let new = files.iter();
        let new: Vec<_> = new
            .filter(|(_, revision)| !signs.contains_key(revision))
            .collect();
        let record = match new.is_empty() {
            true => ContentManifest::default(),
            false => recorded(game).unwrap_or_default(),
        };
        let folder = game.join("mods");
        let seen = several(new, |(file, revision)| {
            let bytes = fs::read(file)?;
            let file = file.strip_prefix(&folder).unwrap_or(file);
            let mut signs = look(&bytes);
            // Whatever spreads from mod to mod makes them larger.
            let mut entries = record.entries().iter();
            let entry = entries.find(|entry| {
                let name = entry.managed_filename();
                name.is_some_and(|name| Path::new(name.as_str()) == file)
            });
            let size = entry.and_then(ManifestEntry::size);
            if size.is_some_and(|size| size != bytes.len() as u64) {
                signs.insert(Sign::Changed, file.display().to_string());
            }
            Ok((revision.clone(), signs))
        });
        let seen = seen.into_iter().collect::<io::Result<Vec<_>>>()?;
        if !seen.is_empty() {
            self.remember(&seen);
        }
        signs.extend(seen);
        Ok(signs)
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

    /// The revisions of those files of a game folder that come from Modrinth or CurseForge, which
    /// look at them as well. Nobody asks about them again until they change.
    async fn published(&self, game: PathBuf, files: Vec<(PathBuf, String)>) -> HashSet<String> {
        let read = blocking(move || {
            // One mod can be there more than once.
            let mut hashes = HashMap::<_, Vec<_>>::new();
            for (file, revision) in files {
                let hash = hex::encode(Sha512::digest(fs::read(&file)?));
                hashes.entry(hash).or_default().push((file, revision));
            }
            Ok((hashes, recorded(&game).unwrap_or_default()))
        });
        let Ok((mut hashes, record)) = read.await else {
            return HashSet::new();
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
            .flatten()
            .collect();
        let asked: Vec<_> = hashes.keys().cloned().collect();
        if !asked.is_empty()
            && let Ok(Ok(known)) = tokio::time::timeout(ASKS, self.content.identify(&asked)).await
        {
            files.extend(
                known
                    .keys()
                    .filter_map(|hash| hashes.remove(hash))
                    .flatten(),
            );
        }
        files.extend(
            hashes.into_values().flatten().filter(|(file, _)| {
                site_of(file).is_some_and(|site| site.ends_with(".forgecdn.net"))
            }),
        );
        let files: HashSet<_> = files.into_iter().map(|(_, revision)| revision).collect();
        self.clear(&files);
        files
    }

    /// The player knows these files.
    pub(crate) fn trust<'a>(&self, mods: &ModSet, files: impl IntoIterator<Item = &'a String>) {
        self.clear(files.into_iter().filter_map(|file| mods.files().get(file)));
    }

    fn clear<'a>(&self, revisions: impl IntoIterator<Item = &'a String>) {
        let rows = revisions
            .into_iter()
            .map(|file| (file.clone(), Signs::new()));
        self.remember(&rows.collect::<Vec<_>>());
    }
}

/// What is switched on in this folder, also behind links.
fn every_file(folder: PathBuf) -> io::Result<Vec<PathBuf>> {
    let (mut files, mut folders, mut seen) = (Vec::new(), vec![folder], HashSet::new());
    while let Some(folder) = folders.pop() {
        if !seen.insert(fs::canonicalize(&folder)?) {
            continue;
        }
        for entry in fs::read_dir(folder)? {
            let (path, name) = entry.map(|entry| (entry.path(), entry.file_name()))?;
            let name = name.to_string_lossy();
            let is_folder = match fs::metadata(&path) {
                // A link to nothing.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                found => found?.is_dir(),
            };
            if is_folder && !name.starts_with('.') {
                folders.push(path);
            } else if !is_folder && !name.ends_with(".disabled") {
                files.push(path);
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        content::{
            model::{CanonicalId, ContentKind},
            provenance::{MANIFEST_FILE, PackInstallation, PackInstalledFile},
        },
        library::LibraryLifecycle,
        testing::{recorded, zip as jar},
    };

    fn game(home: &Path) -> ScopedDirectory {
        let library = LibraryLifecycle::open(home).unwrap();
        let pin = library.admit().unwrap();
        fs::create_dir(home.join("mods")).unwrap();
        ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap()
    }

    /// One that remembers nothing yet and that nobody answers, like without a network.
    pub(crate) fn guard() -> Guard {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        Guard::new(storage, ContentService::at("http://127.0.0.1:9/"))
    }

    /// A link at `from` that leads to `to`.
    pub(crate) fn link(to: &Path, from: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, from).unwrap();
        #[cfg(windows)]
        match to.is_dir() {
            true => std::os::windows::fs::symlink_dir(to, from).unwrap(),
            false => std::os::windows::fs::symlink_file(to, from).unwrap(),
        }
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
        fs::write(home.join("mods/copy.jar"), &file).unwrap();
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
            assert_eq!(guard.admits(&id, &mods()).await.unwrap(), is_known);
            fs::write(home.join("mods/bad.jar"), bad(b"changed")).unwrap();
            assert!(!guard.admits(&id, &mods()).await.unwrap());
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
        assert!(!first.admits(&id, &mods()).await.unwrap());
        assert!(threats.try_recv().unwrap().files.contains_key("bad.jar"));
        let forgotten = "UPDATE looked_at_mods SET signs = '{\"from_the_future\":\"\"}'";
        first.storage.execute(forgotten, []).unwrap();
        assert!(!first.trusts(&mods()));
        fs::rename(&on, &off).unwrap();
        assert!(first.admits(&id, &mods()).await.unwrap());
        fs::rename(&off, &on).unwrap();
        assert!(!first.admits(&id, &mods()).await.unwrap());
        first.trust(&mods(), [&"bad.jar".to_owned()]);
        assert!(first.admits(&id, &mods()).await.unwrap());

        // Axial has downloaded it from there itself.
        let mut manifest = ContentManifest::default();
        let entry = recorded("bad", "v1", ContentKind::Mod, "bad.jar", &bad, vec![]);
        manifest.try_upsert(entry).unwrap();
        let second = guard();
        assert!(!second.admits(&id, &mods()).await.unwrap());
        fs::write(home.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
        assert!(second.admits(&id, &mods()).await.unwrap());
        // Something has added to it since.
        let file = jar(&[("a/B.class", b"harmless"), ("a/C.class", b"more")]);
        fs::write(&on, file).unwrap();
        let mut threats = second.threats();
        assert!(!second.admits(&id, &mods()).await.unwrap());
        let signs = &threats.try_recv().unwrap().files["bad.jar"];
        assert_eq!(signs.keys().collect::<Vec<_>>(), [&Sign::Changed]);
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_listed_is_looked_at_all_the_same() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let game = game(&home);
        let deep = home.join("mods").join("a/".repeat(34));
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("good.jar"), jar(&[("a/B.class", b"harmless")])).unwrap();
        assert!(ModSet::observe(&game).is_err());
        let guard = guard();
        assert!(guard.admits_unlisted(&game).await.unwrap());
        let count = "SELECT count(*) FROM looked_at_mods";
        let read = guard
            .storage
            .read::<u32, StorageError>(|db| Ok(db.query_row(count, [], |row| row.get(0))?));
        // The next launch doesn't read it again.
        assert_eq!(read.unwrap(), 1);
        fs::write(home.join("mods/bad.jar"), bad(b"")).unwrap();
        assert!(!guard.admits_unlisted(&game).await.unwrap());
        let mut manifest = ContentManifest::default();
        let entry = recorded("bad", "v1", ContentKind::Mod, "bad.jar", &bad(b""), vec![]);
        manifest.try_upsert(entry).unwrap();
        fs::write(home.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
        assert!(guard.admits_unlisted(&game).await.unwrap());
        fs::remove_file(home.join("mods/bad.jar")).unwrap();
    }

    #[tokio::test]
    async fn a_linked_mod_is_looked_at_where_it_lies() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let (game, guard) = (game(&home), guard());
        link(&home.join("mods"), &home.join("mods/again"));
        link(&home.join("nothing"), &home.join("mods/gone.jar"));
        let elsewhere = home.join("elsewhere");
        fs::write(&elsewhere, jar(&[("a/B.class", b"harmless")])).unwrap();
        link(&elsewhere, &home.join("mods/linked.jar"));
        assert!(ModSet::observe(&game).is_err());
        assert!(guard.admits_unlisted(&game).await.unwrap());
        // It changes, but the link does not.
        fs::write(&elsewhere, bad(b"")).unwrap();
        assert!(!guard.admits_unlisted(&game).await.unwrap());
    }
}
