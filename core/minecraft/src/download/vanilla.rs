//! Installs a version of Minecraft. All its files come first, and the file that names the
//! version last.

use super::libraries::library_files;
use super::{DownloadError, Progress, assets};
use crate::asset_index::{AssetIndex, LegacyAssetLayout};
use crate::fetch::{self, Hash, Want};
use crate::files::{GameFile, GameFolder, Wanted};
use crate::launch::{JavaVersion, VersionJson};
use crate::manifest;
use crate::portable_path::PortableFileName;
use crate::rules::default_environment;
use crate::runtime::ManagedRuntimeCache;

const MAX_VERSION: u64 = 16 << 20;
const MAX_INDEX: u64 = 64 << 20;

/// What an installed version consists of.
#[derive(Clone, Debug)]
pub struct InstalledFiles {
    pub version_id: String,
    pub files: Vec<GameFile>,
    pub named_assets: Option<LegacyAssetLayout>,
}

/// Installs versions into one library.
#[derive(Clone)]
pub struct Downloader {
    pub(crate) folder: GameFolder,
    pub(crate) runtimes: ManagedRuntimeCache,
    manifest: String,
    java: Option<String>,
    objects: String,
    #[cfg(feature = "test-support")]
    pub(crate) endpoints: Option<super::InstallTestEndpoints>,
}

impl Downloader {
    pub fn new(folder: GameFolder, runtimes: ManagedRuntimeCache) -> Self {
        Self {
            folder,
            runtimes,
            manifest: manifest::MANIFEST_URL.to_owned(),
            java: None,
            objects: assets::SOURCE.to_owned(),
            #[cfg(feature = "test-support")]
            endpoints: None,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_test_endpoints(self, endpoints: super::InstallTestEndpoints) -> Self {
        Self {
            manifest: endpoints.version_manifest().to_owned(),
            java: Some(endpoints.runtime_catalog().to_owned()),
            objects: endpoints.asset_objects().to_owned(),
            endpoints: Some(endpoints),
            ..self
        }
    }

    /// Installs a version, or repairs it. Its files must reach the disk before anything
    /// records them, see `GameFolder::flush`.
    pub async fn install(
        &self,
        id: &str,
        progress: &Progress,
    ) -> Result<(VersionJson, InstalledFiles), DownloadError> {
        progress.step("version_json", 0, 1);
        let (version, json) = self.describe(id).await?;
        progress.step("version_json", 1, 1);
        let (mut files, libraries, (assets, named_assets), ()) = tokio::try_join!(
            self.bring(program(&version)?, "client_jar", progress),
            self.bring(libraries(&version)?, "libraries", progress),
            self.assets(&version, progress),
            self.java(&version.java_version, progress),
        )?;
        progress.step("game_publish", 0, 1);
        files.extend(libraries);
        files.extend(assets);
        files.push(self.folder.write(&description(id), json).await?);
        progress.step("game_publish", 1, 1);
        let installed = InstalledFiles {
            version_id: id.to_owned(),
            files,
            named_assets,
        };
        Ok((version, installed))
    }

    /// Downloads what the version still needs, and leaves it to `install` to put it in place.
    pub async fn prepare(&self, id: &str) -> Result<(), DownloadError> {
        let (version, _) = self.describe(id).await?;
        let sounds = async {
            let Some(index) = index(&version)? else {
                return Ok(());
            };
            let hash = index.sha1.as_deref().and_then(Hash::from_hex);
            let index = fetch::fetch(&Want::new(&index.url, MAX_INDEX).hash(hash)).await?;
            let index = AssetIndex::parse(&index)?;
            let sounds = assets::wanted(&index, &self.objects)?;
            self.folder.prepare(sounds, |_| ()).await
        };
        tokio::try_join!(
            self.folder.prepare(program(&version)?, |_| ()),
            self.folder.prepare(libraries(&version)?, |_| ()),
            sounds,
            self.runtimes
                .prepare(&version.java_version, self.java.as_deref()),
        )?;
        Ok(())
    }

    async fn describe(&self, id: &str) -> Result<(VersionJson, Vec<u8>), DownloadError> {
        check_version_id(id)?;
        let manifest = manifest::fetch_fresh(&self.manifest).await?;
        let entry = manifest.versions.into_iter().find(|entry| entry.id == id);
        let entry = entry.ok_or_else(|| DownloadError::metadata("Mojang does not list it"))?;
        let hash = Hash::from_hex(&entry.sha1);
        let hash = hash.ok_or_else(|| DownloadError::metadata("it has no checksum"))?;
        let want = Want::new(&entry.url, MAX_VERSION).hash(Some(hash));
        let bytes = fetch::fetch(&want).await?;
        let mut version = serde_json::from_slice::<VersionJson>(&bytes)?;
        if version.id != id || !version.inherits_from.is_empty() || version.materialized {
            return Err(DownloadError::metadata("it describes another version"));
        }
        version.apply_launch_defaults(&default_environment());
        Ok((version, bytes))
    }

    pub(crate) async fn bring(
        &self,
        wanted: Vec<Wanted>,
        phase: &str,
        progress: &Progress,
    ) -> Result<Vec<GameFile>, DownloadError> {
        let total = wanted.len();
        if total == 0 {
            return Ok(Vec::new());
        }
        progress.step(phase, 0, total);
        let done = |ready| progress.step(phase, ready, total);
        self.folder.bring(wanted, done).await
    }

    async fn assets(
        &self,
        version: &VersionJson,
        progress: &Progress,
    ) -> Result<(Vec<GameFile>, Option<LegacyAssetLayout>), DownloadError> {
        let Some(wanted) = index(version)? else {
            return Ok(Default::default());
        };
        let path = wanted.path.clone();
        let mut files = self.bring(vec![wanted], "asset_index", progress).await?;
        let read = move |folder: &GameFolder| std::fs::read(folder.root().join(path));
        let bytes = self.folder.run(read).await?;
        let index = AssetIndex::parse(&bytes)?;
        let named = index.named()?;
        let objects = assets::wanted(&index, &self.objects)?;
        let objects = self.bring(objects, "assets", progress).await?;
        let id = &version.asset_index.id;
        if let Some(named) = &named {
            files.extend(assets::name(&self.folder, id, named, &objects).await?);
        }
        files.extend(objects);
        Ok((files, named.map(|named| named.layout)))
    }

    pub(crate) async fn java(
        &self,
        java: &JavaVersion,
        progress: &Progress,
    ) -> Result<(), DownloadError> {
        let done = |ready, total| progress.step("java_runtime", ready, total);
        self.runtimes
            .install(java, self.java.as_deref(), done)
            .await
    }
}

/// Where the file is that describes a version.
pub(crate) fn description(id: &str) -> String {
    format!("versions/{id}/{id}.json")
}

pub(crate) fn client_jar(id: &str) -> String {
    format!("versions/{id}/{id}.jar")
}

/// A version is a folder with files of the same name.
pub(crate) fn check_version_id(id: &str) -> Result<(), DownloadError> {
    is_name(&format!("{id}.json"))
}

fn is_name(name: &str) -> Result<(), DownloadError> {
    match PortableFileName::new_exact(name) {
        Ok(_) if name == name.trim() => Ok(()),
        _ => Err(DownloadError::metadata("a name is not allowed")),
    }
}

/// The game itself and how it writes its log.
fn program(version: &VersionJson) -> Result<Vec<Wanted>, DownloadError> {
    let client = version.downloads.client.as_ref();
    let client = client.ok_or_else(|| DownloadError::metadata("it has no program"))?;
    let path = client_jar(&version.id);
    let mut files = vec![exact(path, &client.url, &client.sha1, client.size)?];
    let log = version.logging.as_ref();
    if let Some(log) = log.and_then(|logging| logging.client.as_ref()) {
        let log = &log.file;
        is_name(&log.id)?;
        let path = format!("assets/log_configs/{}", log.id);
        files.push(exact(path, &log.url, &log.sha1, log.size)?);
    }
    Ok(files)
}

fn libraries(version: &VersionJson) -> Result<Vec<Wanted>, DownloadError> {
    let files = library_files(&version.libraries, &default_environment())?;
    Ok(files.into_iter().map(|file| file.wanted()).collect())
}

fn index(version: &VersionJson) -> Result<Option<Wanted>, DownloadError> {
    let index = &version.asset_index;
    if index.url.is_empty() && index.sha1.is_empty() {
        return Ok(None);
    }
    is_name(&format!("{}.json", index.id))?;
    let path = format!("assets/indexes/{}.json", index.id);
    let wanted = exact(path, &index.url, &index.sha1, index.size)?;
    if wanted.size > Some(MAX_INDEX) {
        return Err(DownloadError::metadata("the list of sounds is too large"));
    }
    Ok(Some(wanted))
}

/// Mojang names the hash and the size of each of its files.
fn exact(path: String, url: &str, sha1: &str, size: i64) -> Result<Wanted, DownloadError> {
    let size = u64::try_from(size).ok().filter(|size| *size > 0);
    if size.is_none() || Hash::from_hex(sha1).is_none() {
        return Err(DownloadError::metadata("a file has no checksum"));
    }
    Ok(Wanted {
        path,
        url: url.to_owned(),
        sha1: Some(sha1.to_ascii_lowercase()),
        size,
        ..Wanted::default()
    })
}
