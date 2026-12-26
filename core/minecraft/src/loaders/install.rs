//! Installs a loader: first the version of Minecraft it belongs to, and then a version of its
//! own beside it.

use super::compose::{LoaderProfileFragment, compose_loader_version};
use super::forge_installer::{ForgeInstaller, invalid, layered};
use super::game_libraries;
use super::processors::Workshop;
use super::types::{LoaderBuildRecord, LoaderError, LoaderInstallSource};
use crate::download::{
    DownloadError, Downloader, InstalledFiles, Progress, check_version_id, client_jar, description,
    library_files,
};
use crate::fetch::{self, Hash, Want};
use crate::files::{GameFile, Wanted};
use crate::launch::{Argument, Library, VersionJson};
use crate::rules::default_environment;
use futures_util::{StreamExt, TryStreamExt, stream};
use std::collections::BTreeMap;

const MAX_PROFILE: u64 = 8 << 20;
const MAX_ARCHIVE: u64 = 128 << 20;
const MAX_HASH: u64 = 1 << 10;
const HASHES: usize = 32;

/// Each of the two is an installed version.
#[derive(Clone, Debug)]
pub struct LoaderInstall {
    pub base: InstalledFiles,
    pub loader: InstalledFiles,
}

impl Downloader {
    /// Installs a loader, or repairs it. The files must reach the disk before anything records
    /// them, see `GameFolder::flush`.
    pub async fn install_loader(
        &self,
        build: &LoaderBuildRecord,
        progress: &Progress,
    ) -> Result<LoaderInstall, LoaderError> {
        let id = &build.version_id;
        check_version_id(id)?;
        let (game, base) = self.install(&build.minecraft_version, progress).await?;
        let client = client_jar(&build.minecraft_version);
        let client = base.files.iter().find(|file| file.path == client);
        let client = client.ok_or_else(|| invalid("the game has no program"))?;
        let (mut version, client, own) = match &build.install_source {
            LoaderInstallSource::ProfileJson { url } => {
                self.follow_profile(url, build, &game, client, progress)
                    .await?
            }
            LoaderInstallSource::InstallerJar { url } => {
                self.use_installer(url, build, &game, client, progress)
                    .await?
            }
            LoaderInstallSource::LegacyArchive { url } => {
                self.change_client(url, build, &game, client, progress)
                    .await?
            }
        };
        progress.step("loader_publish", 0, 1);
        let program = version.downloads.client.get_or_insert_default();
        program.sha1.clone_from(&client.sha1);
        program.size = client.size as i64;
        program.url.clear();
        let json = serde_json::to_vec_pretty(&version)?;
        // It names the others, so it comes last.
        let json = self.folder.write(&description(id), json).await?;
        progress.step("loader_publish", 1, 1);
        let shared = base
            .files
            .iter()
            .filter(|file| !file.path.starts_with("versions/"));
        let files = shared.cloned().chain(own).chain([client, json]);
        let files: BTreeMap<_, _> = files.map(|file| (file.path.clone(), file)).collect();
        let loader = InstalledFiles {
            version_id: id.clone(),
            files: files.into_values().collect(),
            named_assets: base.named_assets,
        };
        Ok(LoaderInstall { base, loader })
    }

    /// Fabric and Quilt describe their version on a server.
    async fn follow_profile(
        &self,
        url: &str,
        build: &LoaderBuildRecord,
        game: &VersionJson,
        client: &GameFile,
        progress: &Progress,
    ) -> Result<(VersionJson, GameFile, Vec<GameFile>), LoaderError> {
        progress.step("profile", 0, 1);
        #[cfg(feature = "test-support")]
        let test_url = self.endpoints.as_ref().map(|endpoints| {
            endpoints.fabric_profile(&build.minecraft_version, &build.loader_version)
        });
        #[cfg(feature = "test-support")]
        let url = test_url.as_ref().map_or(url, |url| url.as_str());
        let profile = fetch_build(&Want::new(url, MAX_PROFILE)).await?;
        let mut profile = serde_json::from_slice::<LoaderProfileFragment>(&profile)?;
        if profile.inherits_from != build.minecraft_version || profile.main_class.is_empty() {
            return Err(invalid("the profile belongs to another version"));
        }
        name_tweaker(&mut profile);
        let version = compose_loader_version(game, &build.version_id, &profile);
        progress.step("profile", 1, 1);
        let libraries = self
            .libraries(&profile.libraries, &BTreeMap::new(), progress)
            .await?;
        let client = self
            .folder
            .copy(client, &client_jar(&build.version_id))
            .await?;
        Ok((version, client, libraries))
    }

    /// Forge and NeoForge have an installer.
    async fn use_installer(
        &self,
        url: &str,
        build: &LoaderBuildRecord,
        game: &VersionJson,
        client: &GameFile,
        progress: &Progress,
    ) -> Result<(VersionJson, GameFile, Vec<GameFile>), LoaderError> {
        let archive = self.archive(url, progress).await?;
        let (archive, installer) = aside(move || {
            let installer = ForgeInstaller::read(&archive)?;
            Ok((archive, installer))
        })
        .await?;
        let parent = &installer.version.inherits_from;
        if !parent.is_empty() && *parent != build.minecraft_version {
            return Err(invalid("the installer belongs to another version"));
        }
        let version = compose_loader_version(game, &build.version_id, &installer.version);
        let libraries = &installer.libraries;
        let mut files = self
            .libraries(libraries, &installer.embedded, progress)
            .await?;
        if let Some(names) = game_libraries::not_in_installer(&build.minecraft_version) {
            files.extend(self.bring(vec![names], "game_libraries", progress).await?);
        }
        if !installer.tools.is_empty() {
            let java = self.runtimes.component_for(&game.java_version);
            let java = java
                .ok_or_else(|| invalid("the game has no Java"))?
                .console_path();
            let folder = &self.folder;
            let shop = Workshop::open(&installer, archive, game, folder, java, &files).await?;
            files.extend(shop.run(progress).await?);
        }
        for library in library_files(libraries, &default_environment())? {
            let path = library.wanted().path;
            if !files.iter().any(|file| file.path == path) {
                return Err(invalid(format!("the installer does not bring {path}")));
            }
        }
        let own = client_jar(&build.version_id);
        let client = if installer.strips_client {
            self.layer(client, None, &own).await?
        } else {
            self.folder.copy(client, &own).await?
        };
        Ok((version, client, files))
    }

    /// Before there were installers, the files of Forge went into the game itself.
    async fn change_client(
        &self,
        url: &str,
        build: &LoaderBuildRecord,
        game: &VersionJson,
        client: &GameFile,
        progress: &Progress,
    ) -> Result<(VersionJson, GameFile, Vec<GameFile>), LoaderError> {
        let archive = self.archive(url, progress).await?;
        let wanted = game_libraries::wanted(&build.minecraft_version, &archive)?;
        let libraries = self.bring(wanted, "game_libraries", progress).await?;
        progress.step("loader_overlay", 0, 1);
        let own = client_jar(&build.version_id);
        let client = self.layer(client, Some(archive), &own).await?;
        progress.step("loader_overlay", 1, 1);
        let version = compose_loader_version(game, &build.version_id, &Default::default());
        Ok((version, client, libraries))
    }

    /// Downloads what a loader is made from.
    async fn archive(&self, url: &str, progress: &Progress) -> Result<Vec<u8>, LoaderError> {
        progress.step("artifacts", 0, 1);
        let hash = published_sha1(url).await?;
        let want = Want::new(url, MAX_ARCHIVE).hash(hash.as_deref().and_then(Hash::from_hex));
        let archive = fetch_build(&want).await?;
        progress.step("artifacts", 1, 1);
        Ok(archive)
    }

    /// Brings the libraries that have an address, and writes the ones that came along.
    async fn libraries(
        &self,
        libraries: &[Library],
        embedded: &BTreeMap<String, Vec<u8>>,
        progress: &Progress,
    ) -> Result<Vec<GameFile>, LoaderError> {
        let mut wanted = Vec::new();
        for library in library_files(libraries, &default_environment())? {
            let Some(bytes) = embedded.get(library.path.as_str()) else {
                if !library.url.is_empty() {
                    wanted.push(library.wanted());
                }
                continue;
            };
            let hash = library.sha1.as_deref().and_then(Hash::from_hex);
            if hash.is_some_and(|hash| !hash.matches(bytes)) {
                return Err(invalid(format!(
                    "the installer has a damaged {}",
                    library.path.as_str()
                )));
            }
        }
        let wanted = stream::iter(wanted).map(|mut wanted: Wanted| async move {
            if wanted.sha1.is_none() {
                wanted.sha1 = published_sha1(&wanted.url).await?;
            }
            Ok::<_, DownloadError>(wanted)
        });
        let wanted = wanted.buffer_unordered(HASHES).try_collect().await?;
        let mut files = self.bring(wanted, "loader_libraries", progress).await?;
        for (path, bytes) in embedded {
            let path = format!("libraries/{path}");
            files.push(self.folder.write(&path, bytes.clone()).await?);
        }
        Ok(files)
    }

    /// Writes the game without its signatures, and with the files of an archive.
    async fn layer(
        &self,
        client: &GameFile,
        archive: Option<Vec<u8>>,
        path: &str,
    ) -> Result<GameFile, LoaderError> {
        let client = self.folder.root().join(&client.path);
        let layered = aside(move || {
            let client = std::fs::read(client)?;
            let jars = [Some(client.as_slice()), archive.as_deref()];
            layered(&jars.into_iter().flatten().collect::<Vec<_>>())
        });
        Ok(self.folder.write(path, layered.await?).await?)
    }
}

/// A build can be gone although a list still names it.
async fn fetch_build(want: &Want) -> Result<Vec<u8>, LoaderError> {
    fetch::fetch(want)
        .await
        .map_err(|error| match error.status() {
            Some(404 | 410) => LoaderError::BuildNotFound("its server does not have it".to_owned()),
            _ => DownloadError::from(error).into(),
        })
}

/// Maven servers have the hash of a file beside it, but old ones not for every file.
async fn published_sha1(url: &str) -> Result<Option<String>, DownloadError> {
    let sha1 = match fetch::fetch(&Want::new(format!("{url}.sha1"), MAX_HASH)).await {
        Err(error) if !error.is_transient() && error.status().is_some() => return Ok(None),
        sha1 => sha1?,
    };
    let sha1 = String::from_utf8_lossy(&sha1);
    let sha1 = sha1.split_whitespace().next().unwrap_or_default();
    match Hash::from_hex(sha1) {
        Some(Hash::Sha1(_)) => Ok(Some(sha1.to_ascii_lowercase())),
        _ => Err(DownloadError::metadata("a published checksum is invalid")),
    }
}

/// Old versions of Fabric start through a program that has to be told the name of Fabric. Only
/// Fabric's own installer adds it.
fn name_tweaker(profile: &mut LoaderProfileFragment) {
    const TWEAKER: [&str; 2] = [
        "--tweakClass",
        "net.fabricmc.loader.launch.FabricClientTweaker",
    ];
    if profile.main_class != "net.minecraft.launchwrapper.Launch" {
        return;
    }
    let arguments = profile.arguments.get_or_insert_default();
    let mut values = arguments.game.iter().flat_map(|argument| &argument.value);
    if !values.any(|value| value.starts_with(TWEAKER[0])) {
        arguments.game.push(Argument {
            rules: Vec::new(),
            value: TWEAKER.map(str::to_owned).into(),
        });
    }
}

/// Runs work that keeps a core busy beside the page.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, LoaderError> + Send + 'static,
) -> Result<T, LoaderError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(std::io::Error::from)?
}
