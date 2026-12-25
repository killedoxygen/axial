//! The files of an installed version, and the check of them before Play.
//!
//! A file is read when it is installed. From then on Axial compares what the disk says about
//! it, and of the sounds and textures only what it says about their folders. It reads again
//! only what differs.

use super::queue::InstallError;
use crate::library::GenerationPin;
use axial_fs::Stamp;
use axial_minecraft::KnownGoodInstallReceipt;
use axial_minecraft::known_good::{KnownGoodIntegrity, KnownGoodRoot};
use axial_minecraft::managed_path::{
    ManagedLibraryFile, ManagedLibraryFileBatch, ManagedLibraryOperation,
};
use axial_minecraft::portable_path::{PortableFileName, PortableRelativePath};
use axial_minecraft::{VersionJson, rules::Environment};
use axial_resource::PhysicalWorkParallelism;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) const MAX_INVENTORY_ENTRIES: usize = 1_000_000;

pub(crate) fn inspection_capacity(
    work: &axial_resource::PhysicalWorkOwner,
    error: axial_resource::PhysicalWorkError,
    stage: &'static str,
) -> InstallError {
    let observed = work.snapshot(axial_resource::PhysicalWorkClass::Foreground);
    tracing::debug!(
        stage,
        cause = ?error,
        active_admissions = observed.active_admissions,
        running_workers = observed.running_workers,
        available_workers = observed.available_workers,
        available_scratch_bytes = observed.available_scratch_bytes,
        "Installed inventory admission refused."
    );
    InstallError::AtCapacity
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Inspection {
    /// Without the sounds and textures of the game, which are most of its files.
    Code,
    All,
}

/// What one look at the instance list may check in all.
pub(crate) struct InventoryBudget {
    remaining_checks: u64,
    remaining_bytes: u64,
}

impl InventoryBudget {
    pub(crate) fn projection() -> Self {
        Self {
            remaining_checks: MAX_INVENTORY_ENTRIES as u64,
            remaining_bytes: axial_minecraft::known_good::MAX_TIER2_AGGREGATE_BYTES,
        }
    }

    pub(crate) fn reserve_record(&mut self, bytes: u64) -> Result<(), InstallError> {
        let remaining = self.remaining_bytes.checked_sub(bytes);
        self.remaining_bytes = remaining.ok_or(InstallError::AtCapacity)?;
        Ok(())
    }

    pub(crate) fn reserve_checks(&mut self, entries: u64) -> Result<(), InstallError> {
        let remaining = self.remaining_checks.checked_sub(entries);
        self.remaining_checks = remaining.ok_or(InstallError::AtCapacity)?;
        Ok(())
    }
}

/// What an installed version consists of.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActivatedVersion {
    /// Set when this exact asset index names no files for old versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_index: Option<[u8; 32]>,
    pub version_id: String,
    /// Sorted by path.
    pub files: Vec<ActivatedFile>,
    /// The folders of sounds and textures, from when each of their files was right.
    #[serde(default)]
    pub folders: BTreeMap<String, Stamp>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActivatedFile {
    pub path: String,
    pub sha1: String,
    pub size: u64,
    /// From when its content was right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
}

const OBJECTS: &str = "assets/objects/";

impl ActivatedFile {
    /// The folder that stands for this file and its neighbours.
    fn folder(&self) -> Option<&str> {
        let folder = self.path.starts_with(OBJECTS).then_some(&self.path)?;
        folder.rsplit_once('/').map(|(folder, _)| folder)
    }

    /// What the disk says now, if the content is right. Reads the file only if it says
    /// something new, and only if it may.
    fn check(&self, root: &Path, may_read: bool) -> Result<Stamp, Damage> {
        let path = root.join(&self.path);
        let now = Stamp::of_file(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Damage::Missing,
            _ => Damage::Changed,
        })?;
        let is_right = self.stamp == Some(now)
            || may_read && now.size() == self.size && self.has_content(&path).unwrap_or(false);
        is_right.then_some(now).ok_or(Damage::Changed)
    }

    fn has_content(&self, path: &Path) -> std::io::Result<bool> {
        let mut file = std::fs::File::open(path)?;
        let mut buffer = vec![0; 128 << 10];
        let (mut hash, mut reading, mut bytes) = (Sha1::new(), Duration::ZERO, 0);
        loop {
            let started = Instant::now();
            let read = file.read(&mut buffer)?;
            reading += started.elapsed();
            if read == 0 {
                break;
            }
            bytes += read as u64;
            hash.update(&buffer[..read]);
        }
        axial_resource::process_physical_work().observe_io(bytes, reading);
        Ok(hex::encode(hash.finalize()) == self.sha1)
    }
}

#[derive(Clone, Copy)]
enum Damage {
    Missing,
    Changed,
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

impl ActivatedVersion {
    pub(crate) fn from_receipt(receipt: &KnownGoodInstallReceipt) -> Self {
        let entries = receipt.inventory().entries().iter();
        let files = entries.filter_map(|entry| {
            let root = match entry.root() {
                KnownGoodRoot::Versions => "versions",
                KnownGoodRoot::Libraries => "libraries",
                KnownGoodRoot::Assets => "assets",
                // Java is shared by many versions and checked on its own.
                KnownGoodRoot::ManagedRuntime { .. } => return None,
            };
            let (digest, size) = match entry.integrity() {
                KnownGoodIntegrity::Sha1 { digest, size }
                | KnownGoodIntegrity::ExactBytes { digest, size } => (digest, size),
                _ => return None,
            };
            Some(ActivatedFile {
                path: format!("{root}/{}", entry.path().as_str()),
                sha1: digest.as_str().to_owned(),
                size: *size,
                stamp: None,
            })
        });
        Self {
            object_index: receipt.inventory().object_index(),
            version_id: receipt.version_id().into(),
            files: files.collect(),
            folders: BTreeMap::new(),
        }
    }

    pub(crate) fn file(&self, path: &str) -> Option<&ActivatedFile> {
        let found = |file: &ActivatedFile| file.path.as_str().cmp(path);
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
        self.inspect(pin, Inspection::All, workers)
            .map(|(receipt, _)| receipt)
    }

    /// Also says whether this version now knows more than before.
    pub(crate) fn inspect(
        mut self,
        pin: GenerationPin,
        inspection: Inspection,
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
        let news = self.check(&root, inspection, true, workers)?;
        let has_news = !news.is_empty();
        for (index, stamp) in news.files {
            self.files[index].stamp = Some(stamp);
        }
        self.folders.extend(news.folders);
        let version = self.read_version(&root)?;
        let client_jar = root.join(self.client_path());
        let index = format!("assets/indexes/{}.json", version.asset_index.id);
        let objects_only = OnceLock::new();
        if let Some(index) = self.file(&index)
            && self.object_index
                == Some(axial_minecraft::known_good::object_index_key(
                    &index.sha1,
                    index.size,
                ))
        {
            let _ = objects_only.set(());
        }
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
            objects_only,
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
        let known = |file: &ActivatedFile| self.folders.get(file.folder()?).copied();
        let mut index = 0;
        let mut groups = Vec::new();
        for group in self
            .files
            .chunk_by(|a, b| a.folder().is_some() && a.folder() == b.folder())
        {
            if inspection == Inspection::All || group[0].folder().is_none() {
                groups.push((index, group));
            }
            index += group.len();
        }
        let cost = |(_, group): &(usize, &[ActivatedFile])| {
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
                    let folder = group[0].folder().filter(|_| trusts_folders);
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
            InstallError::NotReady
        }
    }

    fn read_version(&self, root: &Path) -> Result<VersionJson, InstallError> {
        let path = self.metadata_path();
        if self.file(&path).is_none() || self.file(&self.client_path()).is_none() {
            return Err(InstallError::NotReady);
        }
        let bytes = std::fs::read(root.join(path)).map_err(|_| InstallError::NotReady)?;
        let mut version: VersionJson =
            serde_json::from_slice(&bytes).map_err(|_| InstallError::NotReady)?;
        if version.id != self.version_id
            || (!version.inherits_from.is_empty() && !version.materialized)
        {
            return Err(InstallError::NotReady);
        }
        let replaced =
            version.apply_launch_defaults(&axial_minecraft::rules::default_environment());
        let is_there = |path: &str, sha1: &str, size: u64| {
            self.file(&format!("libraries/{path}"))
                .is_some_and(|file| file.sha1 == sha1 && file.size == size)
        };
        if !replaced
            .iter()
            .all(|jar| is_there(&jar.path, &jar.sha1, jar.size as u64))
        {
            return Err(InstallError::LibrariesCorrupt);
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
}

/// One thread asks the disk about some hundred files as fast as several would. On Apple
/// Silicon more than four slowed it down.
fn check_workers(entries: usize) -> usize {
    let workers = entries.div_ceil(128);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        workers.min(4)
    } else {
        workers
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
        inspection: Inspection,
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
                files.check(&checked.root, inspection, false, workers).ok()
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
    /// Only the asset index can rule out both layouts of old versions.
    objects_only: OnceLock<()>,
    launch: Option<super::vanilla::LaunchInputs>,
    client_jar: PathBuf,
    /// Its game did not come up, so the next one is checked anew.
    is_doubted: AtomicBool,
}

/// An installed version whose files were right. Keeps the library in place while it is used.
#[derive(Clone)]
pub struct InstalledVersionReceipt {
    pin: GenerationPin,
    operation: ManagedLibraryOperation,
    checked: Arc<Checked>,
}

/// The files that an old version wants under their names.
pub(crate) struct LegacyAssetInputs {
    pub(crate) index_id: String,
    pub(crate) assets: axial_minecraft::LegacyAssets,
    installed: InstalledVersionReceipt,
}

impl LegacyAssetInputs {
    pub(crate) fn source_batch(&self) -> ManagedLibraryFileBatch {
        self.installed.operation.file_batch()
    }

    pub(crate) fn source(
        &self,
        file: &axial_minecraft::LegacyAssetFile,
        batch: &mut ManagedLibraryFileBatch,
    ) -> Result<ManagedLibraryFile, InstallError> {
        self.installed
            .open(&format!("assets/{}", file.object_path()), batch)
    }
}

#[derive(Debug)]
pub(crate) enum GameLibrariesError {
    Install(InstallError),
    Physical(axial_resource::PhysicalWorkError),
}

pub(crate) struct GameLibraries {
    pub requirements: axial_minecraft::loaders::game_libraries::Requirements,
    pub sources: Vec<ManagedLibraryFile>,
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
            file.stamp = file.stamp.filter(|_| file.folder().is_some());
        }
        version
    }

    pub(crate) fn library_id(&self) -> String {
        self.pin.library_id().to_string()
    }

    pub(crate) fn library_paths(&self) -> impl Iterator<Item = &str> {
        let paths = self.files().files.iter().map(|file| file.path.as_str());
        paths.filter(|path| path.starts_with("libraries/"))
    }

    /// Identifies every installed file that can hold code or name it.
    pub(crate) fn code_digest(&self) -> [u8; 32] {
        let mut digest = sha2::Sha256::new();
        for ActivatedFile {
            path, sha1, size, ..
        } in &self.files().files
        {
            if !path.starts_with("assets/") {
                digest.update(format!("{path}\0{sha1}\0{size}\n"));
            }
        }
        digest.finalize().into()
    }

    pub(crate) fn into_version(self) -> Arc<VersionJson> {
        self.checked.version.clone()
    }

    pub fn version(&self) -> &VersionJson {
        &self.checked.version
    }

    pub fn client_jar(&self) -> &Path {
        &self.checked.client_jar
    }

    /// Opens a file of the version if it is still the one that was checked.
    fn open(
        &self,
        path: &str,
        batch: &mut ManagedLibraryFileBatch,
    ) -> Result<ManagedLibraryFile, InstallError> {
        let file = self.files().file(path).ok_or(InstallError::NotReady)?;
        file.check(&self.checked.root, false)
            .map_err(|_| InstallError::NotReady)?;
        let path = PortableRelativePath::new_exact(path).map_err(|_| InstallError::NotReady)?;
        let opened = batch.observe_file(&path);
        opened.ok().flatten().ok_or(InstallError::NotReady)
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

    pub(crate) async fn prepare_game_libraries(
        self,
    ) -> Result<(Self, Option<GameLibraries>), GameLibrariesError> {
        use axial_minecraft::loaders::game_libraries;
        use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};

        if !game_libraries::applies_to(&self.version().id) {
            return Ok((self, None));
        }
        let client_path = self.files().client_path();
        let size = self.files().file(&client_path).map(|file| file.size);
        let size = size.ok_or(GameLibrariesError::Install(InstallError::NotReady))?;
        let scratch = game_libraries::scratch_bytes(size)
            .map_err(|_| GameLibrariesError::Install(InstallError::NotReady))?;
        process_physical_work()
            .admit(PhysicalWorkRequest::foreground(
                PhysicalIoClass::Read,
                scratch,
            ))
            .await
            .map_err(GameLibrariesError::Physical)?
            .run(move |_| {
                let mut batch = self.operation.file_batch();
                let bytes = self
                    .open(&client_path, &mut batch)?
                    .read_bounded(size)
                    .map_err(|_| InstallError::NotReady)?;
                let Some(requirements) = game_libraries::recognize(&self.version().id, &bytes)
                    .map_err(|_| InstallError::NotReady)?
                else {
                    return Ok((self, None));
                };
                let sources = requirements.entries().iter().map(|entry| {
                    let path = format!("libraries/{}", entry.path());
                    self.files()
                        .file(&path)
                        .filter(|file| file.sha1 == entry.sha1() && file.size == entry.size())
                        .ok_or(InstallError::NotReady)?;
                    self.open(&path, &mut batch)
                });
                let sources = sources.collect::<Result<_, _>>()?;
                let libraries = GameLibraries {
                    requirements,
                    sources,
                };
                Ok((self, Some(libraries)))
            })
            .await
            .map_err(GameLibrariesError::Physical)?
            .map_err(GameLibrariesError::Install)
    }

    /// The named files that this version's asset index asks for, if any.
    pub(crate) async fn legacy_assets(&self) -> Result<Option<LegacyAssetInputs>, InstallError> {
        use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};

        let index_id = self.version().asset_index.id.clone();
        if index_id.is_empty() || self.checked.objects_only.get().is_some() {
            return Ok(None);
        }
        let index_path = format!("assets/indexes/{index_id}.json");
        let index = self.files().file(&index_path);
        let size = index.ok_or(InstallError::NotReady)?.size;
        // The bounded read and what it is parsed into.
        let scratch = size.checked_mul(4).ok_or(InstallError::AtCapacity)?;
        let installed = self.clone();
        process_physical_work()
            .admit(PhysicalWorkRequest::foreground(
                PhysicalIoClass::Read,
                scratch,
            ))
            .await
            .map_err(|_| InstallError::AtCapacity)?
            .run(move |_| {
                let bytes = installed
                    .open(&index_path, &mut installed.operation.file_batch())?
                    .read_bounded(size)
                    .map_err(|_| InstallError::NotReady)?;
                let Some(assets) =
                    axial_minecraft::legacy_assets(&bytes).map_err(|_| InstallError::NotReady)?
                else {
                    let _ = installed.checked.objects_only.set(());
                    return Ok(None);
                };
                let is_installed = |file: &axial_minecraft::LegacyAssetFile| {
                    installed
                        .files()
                        .file(&format!("assets/{}", file.object_path()))
                        .is_some_and(|found| found.sha1 == file.hash && found.size == file.size)
                };
                if !assets.files.iter().all(is_installed) {
                    return Err(InstallError::NotReady);
                }
                Ok(Some(LegacyAssetInputs {
                    index_id,
                    assets,
                    installed,
                }))
            })
            .await
            .map_err(|_| InstallError::AtCapacity)?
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
    use crate::library::{LibraryLifecycle, LibraryOpenOutcome};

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
            files.push(ActivatedFile {
                path: path.into(),
                sha1: hex::encode(Sha1::digest(bytes)),
                size: bytes.len() as u64,
                stamp: None,
            });
        }
        let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open(temporary.path()) else {
            panic!("isolated library admission");
        };
        (
            temporary,
            library,
            ActivatedVersion {
                object_index: None,
                version_id: "1.21.4".into(),
                files,
                folders: BTreeMap::new(),
            },
        )
    }

    const CHILD: &str = "AXIAL_INVENTORY_PREPARATION_CHILD";

    /// A test running alone in its `preparation_child` process composes the
    /// real process budget; tests sharing the harness process each get their
    /// own, so unrelated tests cannot refuse their non-waiting admissions.
    pub(crate) fn fixture_physical_work() -> axial_resource::PhysicalWorkOwner {
        if std::env::var_os(CHILD).is_some() {
            axial_resource::process_physical_work()
        } else {
            axial_resource::PhysicalWorkOwner::isolated_for_test()
        }
    }

    /// Runs `work` under one non-waiting foreground read admission of the
    /// fixture's physical work owner.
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
        use std::time::{Duration, Instant};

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
        activated.files.push(ActivatedFile {
            path: path.into(),
            sha1: hex::encode(Sha1::digest(bytes)),
            size: bytes.len() as u64,
            stamp: None,
        });
    }

    #[tokio::test]
    async fn asset_layout_follows_the_verified_inventory() {
        let (temporary, library, mut activated) = fixture();
        let index = br#"{"objects":{}}"#;
        let index_path = "assets/indexes/30.json";
        let metadata = br#"{"id":"1.21.4","assetIndex":{"id":"30"}}"#;
        let root = temporary.path();
        put(
            root,
            &mut activated,
            "versions/1.21.4/1.21.4.json",
            metadata,
        );
        put(root, &mut activated, index_path, index);
        let pin = library.admit().unwrap();
        let knows_layout = |key| {
            let mut record = activated.clone();
            record.object_index = Some(key);
            let receipt = admitted(|workers| record.verify(pin.clone(), workers)).unwrap();
            receipt.checked.objects_only.get().is_some()
        };
        let key = axial_minecraft::known_good::object_index_key(
            &hex::encode(Sha1::digest(index)),
            index.len() as u64,
        );
        assert!(knows_layout(key) && !knows_layout([1; 32]));

        let inventory = InventoryRetention::default();
        let reuse =
            || admitted(|workers| inventory.reuse(&pin, "1.21.4", Inspection::All, workers));
        let first = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        inventory.insert(&first);
        assert!(matches!(first.legacy_assets().await, Ok(None)));
        let reused = reuse().unwrap();
        assert!(reused.checked.objects_only.get().is_some());
        std::fs::write(root.join(index_path), b"{}").unwrap();
        assert!(reuse().is_none());
        let changed = admitted(|workers| reused.revalidate(workers));
        assert!(matches!(changed, Err(InstallError::NotReady)));
    }

    #[test]
    fn a_file_is_read_again_only_when_the_disk_says_something_new() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let inspect = |record: &ActivatedVersion| {
            admitted(|workers| {
                record
                    .clone()
                    .inspect(pin.clone(), Inspection::All, workers)
            })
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
    fn a_sound_that_is_lost_or_replaced_is_found_through_its_folder() {
        let (temporary, library, activated) = fixture();
        let pin = library.admit().unwrap();
        let receipt = admitted(|workers| activated.verify(pin.clone(), workers)).unwrap();
        let known = receipt.files().clone();
        let inspect =
            || admitted(|workers| known.clone().inspect(pin.clone(), Inspection::All, workers));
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
