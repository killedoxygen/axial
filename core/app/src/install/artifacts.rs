//! The files of an installed version, and the check of them before Play.
//!
//! A file is read when it is installed. From then on Axial compares what the disk says about
//! it, and of the sounds and textures only what it says about their folders. It reads again
//! only what differs.

use super::queue::InstallError;
use crate::library::GenerationPin;
use axial_fs::Stamp;
use axial_minecraft::files::{Damage, GameFile, check_workers};
use axial_minecraft::launch::bundled_library;
use axial_minecraft::loaders::game_libraries::name_for_forge;
use axial_minecraft::managed_path::ManagedLibraryOperation;
use axial_minecraft::portable_path::PortableFileName;
use axial_minecraft::{InstalledFiles, LegacyAssetLayout, VersionJson, rules::Environment};
use axial_resource::PhysicalWorkParallelism;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Inspection {
    /// Without the sounds and textures of the game, which are most of its files.
    Code,
    All,
}

/// What an installed version consists of.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActivatedVersion {
    pub version_id: String,
    /// Sorted by path.
    pub files: Vec<GameFile>,
    /// How the version reads its sounds by name, if it is an old one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_assets: Option<LegacyAssetLayout>,
    /// The folders of sounds and textures, from when each of their files was right.
    #[serde(default)]
    pub folders: BTreeMap<String, Stamp>,
}

const OBJECTS: &str = "assets/objects/";
/// In the folder of the instance.
const RESOURCES: &str = "resources";

/// The folder that stands for this file and its neighbours.
fn folder(file: &GameFile) -> Option<&str> {
    let path = file.path.starts_with(OBJECTS).then_some(&file.path)?;
    path.rsplit_once('/').map(|(folder, _)| folder)
}

/// What the disk says that the version does not know yet.
#[derive(Default)]
struct News {
    files: Vec<(usize, Stamp)>,
    folders: Vec<(String, Stamp)>,
}

impl News {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }
}

impl From<InstalledFiles> for ActivatedVersion {
    fn from(installed: InstalledFiles) -> Self {
        Self {
            version_id: installed.version_id,
            files: installed.files,
            named_assets: installed.named_assets,
            folders: BTreeMap::new(),
        }
    }
}

impl ActivatedVersion {
    pub(crate) fn file(&self, path: &str) -> Option<&GameFile> {
        let found = |file: &GameFile| file.path.as_str().cmp(path);
        let index = self.files.binary_search_by(found).ok()?;
        self.files.get(index)
    }

    fn metadata_path(&self) -> String {
        format!("versions/{0}/{0}.json", self.version_id)
    }

    fn client_path(&self) -> String {
        format!("versions/{0}/{0}.jar", self.version_id)
    }

    /// Reads every file that has no stamp yet, which is each of a new version.
    pub(crate) fn verify(
        self,
        pin: GenerationPin,
        workers: &PhysicalWorkParallelism,
    ) -> Result<InstalledVersionReceipt, InstallError> {
        self.inspect(pin, workers).map(|(receipt, _)| receipt)
    }

    /// Also says whether this version now knows more than before.
    pub(crate) fn inspect(
        mut self,
        pin: GenerationPin,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(InstalledVersionReceipt, bool), InstallError> {
        let operation = pin
            .managed_library()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        let root = pin
            .read_projection()
            .map_err(|_| InstallError::LibraryUnavailable)?;
        self.files
            .sort_unstable_by(|left, right| left.path.cmp(&right.path));
        let version = self.read_version(&root);
        let news = self.check(&root, Inspection::All, true, workers)?;
        let has_news = !news.is_empty();
        for (index, stamp) in news.files {
            self.files[index].stamp = Some(stamp);
        }
        self.folders.extend(news.folders);
        let version = version?;
        let client_jar = root.join(self.client_path());
        let checked = Checked {
            launch: super::vanilla::LaunchInputs::prepare(
                root.clone(),
                &version,
                &client_jar,
                &self,
            ),
            root,
            files: self,
            version: Arc::new(version),
            client_jar,
            is_doubted: AtomicBool::new(false),
        };
        let receipt = InstalledVersionReceipt {
            pin,
            operation,
            checked: Arc::new(checked),
        };
        Ok((receipt, has_news))
    }

    /// Looks at the disk, and reads what it says something new about if it may.
    /// The first wrong file by path ends it.
    fn check(
        &self,
        root: &Path,
        inspection: Inspection,
        may_read: bool,
        workers: &PhysicalWorkParallelism,
    ) -> Result<News, InstallError> {
        let trusts_folders = axial_fs::dates_folders(&root.join(OBJECTS));
        let known = |file: &GameFile| self.folders.get(folder(file)?).copied();
        let mut index = 0;
        let mut groups = Vec::new();
        for group in self
            .files
            .chunk_by(|a, b| folder(a).is_some() && folder(a) == folder(b))
        {
            if inspection == Inspection::All || folder(&group[0]).is_none() {
                groups.push((index, group));
            }
            index += group.len();
        }
        let cost = |(_, group): &(usize, &[GameFile])| {
            let new = group.iter().filter(|file| file.stamp.is_none());
            (64 << 10) + new.map(|file| file.size).sum::<u64>()
        };
        let ranges = workers.run_weighted_ranges(
            groups.len(),
            check_workers(groups.len()),
            |index| cost(&groups[index]),
            |range| -> Result<News, InstallError> {
                let mut news = News::default();
                for &(first, group) in &groups[range] {
                    let folder = folder(&group[0]).filter(|_| trusts_folders);
                    // Before its files, so that no later change can hide behind it.
                    let now = folder.and_then(|folder| Stamp::of_folder(&root.join(folder)).ok());
                    if now.is_some() && now == known(&group[0]) {
                        continue;
                    }
                    for (index, file) in (first..).zip(group) {
                        let stamp = file
                            .check(root, may_read)
                            .map_err(|damage| self.refusal(&file.path, damage))?;
                        if file.stamp != Some(stamp) {
                            news.files.push((index, stamp));
                        }
                    }
                    news.folders.extend(
                        folder
                            .zip(now)
                            .map(|(folder, now)| (folder.to_owned(), now)),
                    );
                }
                Ok(news)
            },
        );
        let mut news = News::default();
        for range in ranges {
            let range = range?;
            news.files.extend(range.files);
            news.folders.extend(range.folders);
        }
        Ok(news)
    }

    fn refusal(&self, path: &str, damage: Damage) -> InstallError {
        let or = |missing, corrupt| match damage {
            Damage::Missing => missing,
            Damage::Changed => corrupt,
            Damage::Unreadable(trouble) => InstallError::Files(trouble),
        };
        if path == self.client_path() {
            or(
                InstallError::ClientJarMissing,
                InstallError::ClientJarCorrupt,
            )
        } else if path == self.metadata_path() {
            or(InstallError::VersionJsonMissing, InstallError::NotReady)
        } else if path.starts_with("libraries/") || path.starts_with("assets/log_configs/") {
            or(
                InstallError::LibrariesMissing,
                InstallError::LibrariesCorrupt,
            )
        } else if path.starts_with("assets/indexes/") {
            or(
                InstallError::AssetIndexMissing,
                InstallError::AssetIndexCorrupt,
            )
        } else {
            or(InstallError::NotReady, InstallError::NotReady)
        }
    }

    fn read_version(&mut self, root: &Path) -> Result<VersionJson, InstallError> {
        let path = self.metadata_path();
        if self.file(&path).is_none() || self.file(&self.client_path()).is_none() {
            return Err(InstallError::NotReady);
        }
        let bytes =
            std::fs::read(root.join(path)).map_err(|error| InstallError::Files(error.into()))?;
        let mut version: VersionJson =
            serde_json::from_slice(&bytes).map_err(|_| InstallError::NotReady)?;
        if version.id != self.version_id
            || (!version.inherits_from.is_empty() && !version.materialized)
        {
            return Err(InstallError::NotReady);
        }
        let replaced =
            version.apply_launch_defaults(&axial_minecraft::rules::default_environment());
        for jar in replaced {
            let file = GameFile {
                path: format!("libraries/{}", jar.path),
                sha1: jar.sha1,
                size: jar.size as u64,
                stamp: None,
            };
            let is_listed = self
                .file(&file.path)
                .is_some_and(|known| known.sha1 == file.sha1 && known.size == file.size);
            if !is_listed {
                let bytes = bundled_library(&jar.url).ok_or(InstallError::LibrariesCorrupt)?;
                self.renew(root, file, bytes)
                    .map_err(|error| InstallError::Files(error.into()))?;
            }
        }
        let index = &version.asset_index.id;
        if !index.is_empty()
            && (PortableFileName::new_exact(index).is_err()
                || self.file(&format!("assets/indexes/{index}.json")).is_none())
        {
            return Err(InstallError::NotReady);
        }
        Ok(version)
    }

    /// Puts a library that comes with this Axial in the place of the one from an older Axial.
    fn renew(&mut self, root: &Path, file: GameFile, bytes: &[u8]) -> io::Result<()> {
        // Another version may have it already.
        if file.check(root, true).is_err() {
            let path = axial_fs::inside(root, &file.path)?;
            fs::create_dir_all(path.parent().unwrap_or(root))?;
            axial_fs::write(&path, bytes)?;
        }
        let found = |known: &GameFile| known.path.cmp(&file.path);
        match self.files.binary_search_by(found) {
            Ok(index) => self.files[index] = file,
            Err(index) => self.files.insert(index, file),
        }
        Ok(())
    }
}

/// How many checked versions are kept, so that Play does not read their lists again.
const MAX_RETAINED_INVENTORIES: usize = 2;

/// The versions that were checked last. They hold neither a file nor the library open.
#[derive(Clone, Default)]
pub(crate) struct InventoryRetention {
    checked: Arc<Mutex<Vec<Arc<Checked>>>>,
}

impl InventoryRetention {
    fn checked(&self) -> std::sync::MutexGuard<'_, Vec<Arc<Checked>>> {
        self.checked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn release_idle(&self) {
        self.checked()
            .retain(|checked| Arc::strong_count(checked) > 1);
    }

    /// The last check of this version, if the disk still says the same.
    pub(crate) fn reuse(
        &self,
        pin: &GenerationPin,
        version_id: &str,
        workers: &PhysicalWorkParallelism,
    ) -> Option<InstalledVersionReceipt> {
        let is_wanted = |checked: &&Arc<Checked>| {
            checked.files.version_id == version_id && !checked.is_doubted.load(Ordering::Relaxed)
        };
        let checked = self.checked().iter().find(is_wanted)?.clone();
        let receipt = InstalledVersionReceipt {
            pin: pin.clone(),
            operation: pin.managed_library().ok()?,
            checked,
        };
        let checked = &receipt.checked;
        let news = (pin.read_projection().ok()? == checked.root)
            .then(|| {
                let files = &checked.files;
                let all = Inspection::All;
                files.check(&checked.root, all, false, workers).ok()
            })
            .flatten();
        if news.is_some_and(|news| news.is_empty()) {
            return Some(receipt);
        }
        self.checked().retain(|other| !Arc::ptr_eq(other, checked));
        None
    }

    pub(crate) fn insert(&self, receipt: &InstalledVersionReceipt) {
        let new = &receipt.checked;
        let mut checked = self.checked();
        checked.retain(|other| other.files.version_id != new.files.version_id);
        if checked.len() == MAX_RETAINED_INVENTORIES {
            checked.remove(0);
        }
        checked.push(new.clone());
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.checked().len()
    }
}

struct Checked {
    root: PathBuf,
    files: ActivatedVersion,
    version: Arc<VersionJson>,
    launch: Option<super::vanilla::LaunchInputs>,
    client_jar: PathBuf,
    /// Its game did not come up, so the next one is checked anew.
    is_doubted: AtomicBool,
}

/// An installed version whose files were right. The library stays in place while this
/// exists.
#[derive(Clone)]
pub struct InstalledVersionReceipt {
    pin: GenerationPin,
    operation: ManagedLibraryOperation,
    checked: Arc<Checked>,
}

/// A file of the library that an old game reads from the folder of its instance.
pub(crate) struct GameFolderFile {
    pub from: PathBuf,
    /// Below the folder of the instance.
    pub to: String,
}

impl std::fmt::Debug for InstalledVersionReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstalledVersionReceipt")
            .field("version", &self.checked.files.version_id)
            .finish_non_exhaustive()
    }
}

impl InstalledVersionReceipt {
    /// What to store about the version.
    pub(crate) fn files(&self) -> &ActivatedVersion {
        &self.checked.files
    }

    /// A damaged file can keep its size and date, and then the game does not come up.
    /// The returned list has the next check read again what runs.
    pub(crate) fn doubt(&self) -> ActivatedVersion {
        self.checked.is_doubted.store(true, Ordering::Relaxed);
        let mut version = self.files().clone();
        for file in &mut version.files {
            file.stamp = file.stamp.filter(|_| folder(file).is_some());
        }
        version
    }

    pub(crate) fn library_paths(&self) -> impl Iterator<Item = &str> {
        let paths = self.files().files.iter().map(|file| file.path.as_str());
        paths.filter(|path| path.starts_with("libraries/"))
    }

    /// Where the libraries are.
    pub(crate) fn libraries(&self) -> impl Iterator<Item = PathBuf> {
        let paths = self.library_paths().filter(|path| path.ends_with(".jar"));
        paths.map(|path| self.checked.root.join(path))
    }

    /// Where the sounds and textures are that fill more than a page of the disk.
    pub(crate) fn objects(&self) -> impl Iterator<Item = PathBuf> {
        let files = self.files().files.iter();
        let large = files.filter(|file| folder(file).is_some() && file.size > 4096);
        large.map(|file| self.checked.root.join(&file.path))
    }

    /// Identifies every installed file that can hold code or name it.
    pub(crate) fn code_digest(&self) -> [u8; 32] {
        let mut digest = sha2::Sha256::new();
        for GameFile {
            path, sha1, size, ..
        } in &self.files().files
        {
            if !path.starts_with("assets/") {
                digest.update(format!("{path}\0{sha1}\0{size}\n"));
            }
        }
        digest.finalize().into()
    }

    pub fn version(&self) -> &VersionJson {
        &self.checked.version
    }

    pub fn client_jar(&self) -> &Path {
        &self.checked.client_jar
    }

    pub fn revalidate(&self, workers: &PhysicalWorkParallelism) -> Result<(), InstallError> {
        self.look_again(Inspection::All, workers)
    }

    /// Checks again what runs. The sounds and textures of the game only had to be
    /// whole when the launch began, and they are most of the files.
    pub(crate) fn revalidate_code(
        &self,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), InstallError> {
        self.look_again(Inspection::Code, workers)
    }

    fn look_again(
        &self,
        inspection: Inspection,
        workers: &PhysicalWorkParallelism,
    ) -> Result<(), InstallError> {
        self.pin.revalidate().map_err(|_| InstallError::NotReady)?;
        self.files()
            .check(&self.checked.root, inspection, false, workers)
            .map(drop)
            .map_err(|_| InstallError::NotReady)
    }

    /// The files that this version reads from the folder of its instance.
    pub(crate) fn game_folder_files(&self) -> Result<Vec<GameFolderFile>, InstallError> {
        let root = &self.checked.root;
        let libraries = self.library_paths().filter_map(|path| {
            Some(GameFolderFile {
                from: root.join(path),
                to: format!("lib/{}", name_for_forge(path)?),
            })
        });
        let mut files = libraries.collect::<Vec<_>>();
        if self.files().named_assets == Some(LegacyAssetLayout::Resources) {
            let index = &self.version().asset_index.id;
            let index = std::fs::read(root.join(format!("assets/indexes/{index}.json")));
            let index = index.map_err(|error| InstallError::Files(error.into()))?;
            let named = axial_minecraft::legacy_assets(&index).ok().flatten();
            let named = named.ok_or(InstallError::AssetIndexCorrupt)?;
            files.extend(named.files.iter().map(|file| GameFolderFile {
                from: root.join("assets").join(file.object_path()),
                to: format!("{RESOURCES}/{}", file.path.as_str()),
            }));
        }
        Ok(files)
    }

    /// Where an old version reads its sounds by name.
    pub(crate) fn named_assets(&self, game: &Path) -> Option<PathBuf> {
        let index = &self.version().asset_index.id;
        Some(match self.files().named_assets? {
            LegacyAssetLayout::Resources => game.join(RESOURCES),
            LegacyAssetLayout::Virtual => self.checked.root.join("assets/virtual").join(index),
        })
    }

    pub(crate) fn launch_inputs(
        &self,
        root: &Path,
        environment: &Environment,
    ) -> Option<&super::vanilla::LaunchInputs> {
        self.checked
            .launch
            .as_ref()
            .filter(|inputs| inputs.matches(root, environment))
    }

    pub(crate) async fn prepare_natives(
        &self,
        library: &ManagedLibraryOperation,
        root: &Path,
        environment: &Environment,
        retention: Option<super::vanilla::NativeRetention>,
        purpose: super::vanilla::NativeUse,
    ) -> Result<Option<super::vanilla::PreparedNatives>, super::vanilla::NativePreparationError>
    {
        self.operation
            .validate_read_projection(root)
            .map_err(|_| super::vanilla::NativePreparationError::Changed)?;
        let selected = match self.launch_inputs(root, environment) {
            Some(inputs) => inputs.natives(),
            None => {
                super::vanilla::select_natives(root, self.version(), environment, self.files())?
            }
        };
        super::vanilla::prepare_natives(library, root, selected, retention, purpose).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::library::LibraryLifecycle;
    use sha1::Sha1;
    use std::time::{Duration, Instant};

    fn fixture() -> (tempfile::TempDir, LibraryLifecycle, ActivatedVersion) {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let mut files = Vec::new();
        for (path, bytes) in [
            (
                "versions/1.21.4/1.21.4.json",
                &br#"{"id":"1.21.4","type":"release"}"#[..],
            ),
            ("assets/objects/aa/second", &b"second payload"[..]),
            ("versions/1.21.4/1.21.4.jar", &b"fixture client"[..]),
            ("assets/objects/aa/first", &b"first payload"[..]),
        ] {
            let target = temporary.path().join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, bytes).unwrap();
            files.push(GameFile {
                path: path.into(),
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
                stamp: None,
            });
        }
        let library = LibraryLifecycle::open(temporary.path()).unwrap();
        (
            temporary,
            library,
            ActivatedVersion {
                version_id: "1.21.4".into(),
                files,
                named_assets: None,
                folders: BTreeMap::new(),
            },
        )
    }

    const CHILD: &str = "AXIAL_INVENTORY_PREPARATION_CHILD";

    /// A test in a `preparation_child` process uses the budget of the process.
    /// Others get their own, so that they can't refuse each other's work.
    pub(crate) fn fixture_physical_work() -> axial_resource::PhysicalWorkOwner {
        if std::env::var_os(CHILD).is_some() {
            axial_resource::process_physical_work()
        } else {
            axial_resource::PhysicalWorkOwner::isolated_for_test()
        }
    }

    /// Runs `work` under one read admission that doesn't wait.
    pub(crate) fn admitted<T>(work: impl FnOnce(&PhysicalWorkParallelism) -> T) -> T {
        fixture_physical_work()
            .try_run_inline_parallel(
                axial_resource::PhysicalWorkRequest::foreground(
                    axial_resource::PhysicalIoClass::Read,
                    0,
                ),
                work,
            )
            .expect("fixture inventory worker")
    }

    pub(crate) async fn preparation_child(selector: &str) -> bool {
        if std::env::var(CHILD).ok().as_deref() == Some(selector) {
            return true;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", selector, "--nocapture"])
            .env(CHILD, selector)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let observed = loop {
            match child.try_wait() {
                Ok(None) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => break result,
            }
        };
        if !matches!(&observed, Ok(Some(_))) {
            let _ = child.kill();
        }
        let joined = child.wait();
        assert!(
            matches!(&observed, Ok(Some(status)) if status.success())
                && joined.as_ref().is_ok_and(|status| status.success()),
            "isolated preparation control: observed={observed:?}, joined={joined:?}",
        );
        false
    }

    /// Puts a file on the disk and into the list, in place of an older one.
    fn put(root: &Path, activated: &mut ActivatedVersion, path: &str, bytes: &[u8]) {
        let target = root.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, bytes).unwrap();
        activated.files.retain(|file| file.path != path);
        activated.files.push(GameFile {
            path: path.into(),
            sha1: hex::encode(Sha1::digest(bytes)),
            size: bytes.len() as u64,
            stamp: None,
        });
    }

    #[test]
    fn an_old_version_reads_files_from_the_folder_of_its_instance() {
        let (temporary, library, mut activated) = fixture();
        let root = temporary.path().canonicalize().unwrap();
        let hash = "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12";
        let metadata = br#"{"id":"1.21.4","assetIndex":{"id":"legacy"}}"#;
        let index = serde_json::json!({
            "map_to_resources": true,
            "objects": { "sound/step.ogg": { "hash": hash, "size": 3 } },
        });
        let index = serde_json::to_vec(&index).unwrap();
        let index_path = "assets/indexes/legacy.json";
        let library_path = format!("libraries/fml/{hash}-argo-2.25.jar");
        for (path, bytes) in [
            ("versions/1.21.4/1.21.4.json", &metadata[..]),
            (index_path, &index),
            (&library_path, b"library"),
        ] {
            put(&root, &mut activated, path, bytes);
        }
        let pin = library.admit().unwrap();
        let verify = |layout| {
            let mut version = activated.clone();
            version.named_assets = layout;
            admitted(|workers| version.verify(pin.clone(), workers)).unwrap()
        };
        let game = Path::new("game");
        let files = |receipt: &InstalledVersionReceipt| {
            let files = receipt.game_folder_files().unwrap().into_iter();
            files.map(|file| (file.from, file.to)).collect::<Vec<_>>()
        };
        let argo = (root.join(&library_path), "lib/argo-2.25.jar".to_owned());

        let new = verify(None);
        assert!(new.named_assets(game).is_none());
        assert_eq!(files(&new), [argo.clone()]);
        let by_name = verify(Some(LegacyAssetLayout::Virtual));
        let folder = root.join("assets/virtual/legacy");
        assert_eq!(by_name.named_assets(game), Some(folder));
        let oldest = verify(Some(LegacyAssetLayout::Resources));
        assert_eq!(oldest.named_assets(game), Some(game.join("resources")));
        let sound = root.join("assets/objects/2f").join(hash);
        let step = (sound, "resources/sound/step.ogg".to_owned());
        assert_eq!(files(&oldest), [argo, step]);

        let inventory = InventoryRetention::default();
        let reuse = || admitted(|workers| inventory.reuse(&pin, "1.21.4", workers));
        inventory.insert(&oldest);
        assert!(reuse().is_some());
        std::fs::write(root.join(index_path), b"{}").unwrap();
        assert!(reuse().is_none());
        let changed = admitted(|workers| oldest.revalidate(workers));
        assert!(matches!(changed, Err(InstallError::NotReady)));
    }

    #[test]
    fn a_file_is_read_again_only_when_the_disk_says_something_new() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let inspect = |record: &ActivatedVersion| {
            admitted(|workers| record.clone().inspect(pin.clone(), workers))
        };
        let (receipt, has_news) = inspect(&activated).unwrap();
        assert!(has_news);
        // What a restart finds.
        let stored = serde_json::to_string(receipt.files()).unwrap();
        let known: ActivatedVersion = serde_json::from_str(&stored).unwrap();
        assert!(!inspect(&known).unwrap().1);

        // Only reading can tell this one from the installed file.
        let client = temporary.path().join("versions/1.21.4/1.21.4.jar");
        let date = std::fs::metadata(&client).unwrap().modified().unwrap();
        let rewrite = |bytes: &[u8]| std::fs::write(&client, bytes).unwrap();
        rewrite(b"changed client");
        let file = std::fs::File::options().write(true).open(&client).unwrap();
        file.set_modified(date).unwrap();
        assert!(!inspect(&known).unwrap().1);
        let unknown = inspect(&activated);
        assert!(matches!(unknown, Err(InstallError::ClientJarCorrupt)));

        file.set_modified(date + Duration::from_secs(1)).unwrap();
        let changed = inspect(&known);
        assert!(matches!(changed, Err(InstallError::ClientJarCorrupt)));
        rewrite(b"fixture client");
        assert!(inspect(&known).unwrap().1);
        std::fs::remove_file(&client).unwrap();
        assert!(matches!(
            inspect(&known),
            Err(InstallError::ClientJarMissing)
        ));
    }

    #[test]
    fn an_update_of_axial_renews_its_own_library_in_an_installed_version() {
        let (temporary, library, mut activated) = fixture();
        let root = temporary.path();
        let metadata = br#"{"id":"1.21.4",
            "minecraftArguments":"--tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
            "libraries":[{"name":"net.minecraft:launchwrapper:1.9"}]}"#;
        put(
            root,
            &mut activated,
            "versions/1.21.4/1.21.4.json",
            metadata,
        );
        let pin = library.admit().unwrap();
        let inspect = |record: &ActivatedVersion| {
            admitted(|workers| record.clone().inspect(pin.clone(), workers)).unwrap()
        };
        let path = "libraries/run/axial/tweaks/1/tweaks-1.jar";
        let first = inspect(&activated).0.files().clone();
        let new = std::fs::read(root.join(path)).unwrap();
        put(root, &mut activated, path, b"from an older Axial");
        // The second one stands for another version that shares the library.
        for _ in 0..2 {
            let (receipt, has_news) = inspect(&activated);
            assert!(has_news && receipt.files().file(path) != activated.file(path));
            assert_eq!(
                receipt.files().file(path).unwrap().sha1,
                first.file(path).unwrap().sha1
            );
            assert_eq!(std::fs::read(root.join(path)).unwrap(), new);
            assert!(!inspect(receipt.files()).1);
        }
    }

    #[test]
    fn a_sound_that_is_lost_or_replaced_is_found_through_its_folder() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let receipt = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        let known = receipt.files().clone();
        let inspect = || admitted(|workers| known.clone().inspect(pin.clone(), workers));
        let revalidate = || admitted(|workers| receipt.revalidate(workers));
        let sound = temporary.path().join("assets/objects/aa/first");
        let new = temporary.path().join("assets/objects/aa/new");
        std::fs::write(&new, b"other payload").unwrap();
        // Only a neighbour came.
        assert!(inspect().is_ok() && revalidate().is_ok());
        std::fs::rename(&new, &sound).unwrap();
        assert!(inspect().is_err() && revalidate().is_err());
        std::fs::remove_file(&sound).unwrap();
        assert!(inspect().is_err() && revalidate().is_err());
        assert!(admitted(|workers| receipt.revalidate_code(workers)).is_ok());
        std::fs::write(&sound, b"first payload").unwrap();
        assert!(inspect().unwrap().1);
    }

    #[tokio::test]
    async fn natives_come_from_a_checked_jar_without_a_checksum_of_the_provider() {
        use std::io::Write;

        let (temporary, library, mut activated) = fixture();
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file(
                "fixture-native.bin",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(b"owned native fixture").unwrap();
        let archive = archive.finish().unwrap().into_inner();
        let version = serde_json::to_vec(&serde_json::json!({
            "id": "1.21.4", "type": "release", "libraries": [{
                "name": "fixture:native:1",
                "natives": {
                    "osx": "fixture-native", "linux": "fixture-native",
                    "windows": "fixture-native"
                },
                "downloads": {"classifiers": {"fixture-native": {
                    "path": "fixture/native.jar", "size": archive.len(),
                    "url": "https://invalid.example/native.jar"
                }}}
            }]
        }))
        .unwrap();
        let root = temporary.path();
        put(
            root,
            &mut activated,
            "versions/1.21.4/1.21.4.json",
            &version,
        );
        put(
            root,
            &mut activated,
            "libraries/fixture/native.jar",
            &archive,
        );
        let pin = library.admit().unwrap();
        let receipt = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        let natives = receipt
            .prepare_natives(
                &pin.managed_library().unwrap(),
                root,
                &axial_minecraft::default_environment(),
                None,
                crate::install::vanilla::NativeUse::Launch,
            )
            .await
            .unwrap()
            .unwrap();
        let native = natives.path().join("fixture-native.bin");
        assert_eq!(std::fs::read(&native).unwrap(), b"owned native fixture");
        natives.revalidate().unwrap();
        natives.settle().unwrap();
        assert!(!native.exists());
    }
}
