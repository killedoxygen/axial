//! Retained Modrinth pack manifests and authenticated payload planning.
//!
//! An archive is retained by the plan so preview and execution cannot quietly
//! reopen different bytes. Publication belongs to the content mutation owner.

use super::catalog::ContentService;
use super::install::{MutationError, PlannedFile};
use super::model::{
    CanonicalContent, CanonicalId, ContentKind, ContentVersion, DependencyKind, FileRef,
    LoaderGameFilter, ProviderId, VersionIdentity,
};
use super::provenance::ManagedContentFileName;
use super::resolve::{ResolutionTarget, pick_filtered_version, pick_version};
use crate::{instances::game::Game, tasks::CancellationToken};
use axial_minecraft::fetch::{self, FetchError, Hash, Want};
use axial_minecraft::loaders::LoaderComponentId;
use axial_minecraft::portable_path::{
    PortableFileName, PortableRelativePath, managed_content_name_is_reserved,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex};
use ts_rs::TS;
use url::{Host, Url};

const INDEX_FILE: &str = "modrinth.index.json";
const MAX_INDEX_BYTES: u64 = 8 << 20;
pub const MAX_PACK_ARCHIVE_BYTES: u64 = 512 << 20;
pub const MAX_PACK_FILE_BYTES: u64 = 512 << 20;
pub(crate) const MAX_OVERRIDE_ENTRY_BYTES: u64 = 128 << 20;
pub(crate) const MAX_OVERRIDE_TOTAL_BYTES: u64 = 2 << 30;
const MAX_ARCHIVE_ENTRIES: usize = 30_000;
const MAX_INDEX_FILES: usize = 10_000;
/// Declared payload bytes across every indexed file of one pack.
const MAX_INDEX_DOWNLOAD_BYTES: u64 = 4 << 30;
/// Download hosts the Modrinth pack format permits. A pack imported from a
/// file has no provider review, so each of its files must use one of them.
const LOCAL_DOWNLOAD_HOSTS: [&str; 4] = [
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];
const MAX_RETAINED_LOCAL_PACKS: usize = 2;

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("modpack metadata is invalid: {0}")]
    Invalid(&'static str),
    #[error("this modpack format is not supported")]
    Unsupported,
    #[error("the modpack exceeds the supported size limit")]
    TooLarge,
    #[error("the selected modpack files changed; review the pack again")]
    SelectionChanged,
    #[error("This modpack has no version for this Minecraft version and loader.")]
    NoMatchingVersion,
    #[error("modpack destinations conflict: {0}")]
    Conflict(String),
    #[error("a modpack payload failed integrity verification")]
    Integrity,
    #[error("modpack staging was cancelled")]
    Cancelled,
    #[error("a modpack download failed")]
    Download,
    #[error("modpack provider metadata could not be resolved")]
    Provider,
    #[error("a modpack file downloads from a host that is not allowed")]
    DisallowedHost,
}

pub type PackResult<T> = Result<T, PackError>;

async fn download(want: &Want, cancel: &CancellationToken) -> PackResult<Vec<u8>> {
    let downloaded = cancel.run(fetch::fetch(want)).await;
    downloaded
        .ok_or(PackError::Cancelled)?
        .map_err(|error| match error {
            FetchError::WrongHash | FetchError::WrongSize { .. } => PackError::Integrity,
            FetchError::TooLarge { .. } => PackError::TooLarge,
            _ => PackError::Download,
        })
}

/// The strongest hash that the metadata gives.
fn published_hash(sha512: Option<&str>, sha1: Option<&str>) -> PackResult<Hash> {
    let hash = sha512.or(sha1).and_then(Hash::from_hex);
    hash.ok_or(PackError::Integrity)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackLoader {
    pub component_id: LoaderComponentId,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackFile {
    pub path: String,
    pub url: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub size: Option<u64>,
}

impl PackFile {
    /// The name under which the game loads this file, also when the pack
    /// brings it switched off.
    pub fn filename(&self) -> &str {
        let name = self.path.rsplit('/').next().unwrap_or(&self.path);
        name.strip_suffix(".disabled").unwrap_or(name)
    }

    pub(super) fn enabled(&self) -> bool {
        !self.path.ends_with(".disabled")
    }

    pub fn kind(&self) -> Option<ContentKind> {
        content_kind(&self.path)
    }

    /// Old packs leave out a size or the hash that Axial goes by. Then the file is read once
    /// to learn them.
    pub(crate) async fn authenticated_file(
        &self,
        cancel: &CancellationToken,
    ) -> PackResult<FileRef> {
        let (size, sha512) = match (self.size, &self.sha512) {
            (Some(size), Some(sha512)) => (size, sha512.clone()),
            _ => {
                let hash = published_hash(self.sha512.as_deref(), self.sha1.as_deref())?;
                let want = Want::new(&self.url, MAX_PACK_FILE_BYTES)
                    .size(self.size)
                    .hash(hash);
                let bytes = download(&want, cancel).await?;
                (bytes.len() as u64, hex::encode(Sha512::digest(&bytes)))
            }
        };
        Ok(FileRef {
            filename: self.filename().into(),
            url: self.url.clone(),
            size: Some(size),
            sha512: Some(sha512),
            sha1: self.sha1.clone(),
            primary: true,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackIndex {
    pub name: String,
    pub version: String,
    pub minecraft: String,
    pub loader: Option<PackLoader>,
    pub files: Vec<PackFile>,
}

#[derive(Clone, Debug)]
struct PackOverride {
    path: String,
    archive_index: usize,
    size: u64,
    sha512: String,
}

/// The retained bytes confer read authority only. No caller path is retained.
#[derive(Clone, Debug)]
pub struct PackArchive {
    bytes: Arc<[u8]>,
    fingerprint: String,
    index: PackIndex,
    overrides: Vec<PackOverride>,
}

impl PackArchive {
    pub fn read(bytes: impl Into<Arc<[u8]>>) -> PackResult<Self> {
        let bytes = bytes.into();
        if bytes.len() as u64 > MAX_PACK_ARCHIVE_BYTES {
            return Err(PackError::TooLarge);
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_ref()))
            .map_err(|_| PackError::Invalid("not a readable zip archive"))?;
        if zip.len() > MAX_ARCHIVE_ENTRIES {
            return Err(PackError::TooLarge);
        }
        let mut index_position = None;
        for position in 0..zip.len() {
            let entry = zip
                .by_index(position)
                .map_err(|_| PackError::Invalid("unreadable archive entry"))?;
            if entry
                .name()
                .map_err(|_| PackError::Invalid("unreadable archive entry"))?
                == INDEX_FILE
            {
                if index_position.replace(position).is_some() || !regular_entry(&entry) {
                    return Err(PackError::Invalid("duplicate or nonregular pack index"));
                }
            }
        }
        let index_position = index_position.ok_or(PackError::Unsupported)?;
        let raw = read_entry(&mut zip, index_position, MAX_INDEX_BYTES)?;
        let index = parse_pack_index(
            std::str::from_utf8(&raw).map_err(|_| PackError::Invalid("index is not UTF-8"))?,
        )?;
        let overrides = inspect_overrides(&mut zip)?;
        let fingerprint = hex::encode(Sha256::digest(bytes.as_ref()));
        drop(zip);
        Ok(Self {
            bytes,
            fingerprint,
            index,
            overrides,
        })
    }

    pub fn index(&self) -> &PackIndex {
        &self.index
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub(crate) fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }

    /// An archive without provider review must carry the format's complete
    /// integrity facts and use only its permitted download hosts.
    pub fn check_local(&self) -> PackResult<()> {
        for file in &self.index.files {
            if file.sha1.is_none() || file.sha512.is_none() || file.size.is_none() {
                return Err(PackError::Invalid("file is missing its hashes or size"));
            }
            if !allowed_local_host(&file.url) {
                return Err(PackError::DisallowedHost);
            }
        }
        Ok(())
    }

    /// Full imports may include overrides. Selected imports must be created
    /// from a reviewed file preview and cannot include arbitrary config files.
    pub fn plan_all(&self, include_overrides: bool) -> PackResult<PackPlan> {
        self.plan(self.index.files.clone(), include_overrides)
    }

    fn plan(&self, files: Vec<PackFile>, include_overrides: bool) -> PackResult<PackPlan> {
        let overrides = if include_overrides {
            self.overrides.clone()
        } else {
            Vec::new()
        };
        let destinations = files
            .iter()
            .map(|f| f.path.as_str())
            .chain(overrides.iter().map(|f| f.path.as_str()))
            .collect::<Vec<_>>();
        validate_destinations(destinations)?;
        Ok(PackPlan {
            archive: self.clone(),
            files,
            overrides,
        })
    }
}

/// The files that a pack brings itself.
pub(crate) struct Overrides {
    zip: zip::ZipArchive<Cursor<Arc<[u8]>>>,
    positions: HashMap<String, usize>,
}

impl Overrides {
    pub(crate) fn read(&mut self, path: &str) -> PackResult<Vec<u8>> {
        let position = self
            .positions
            .get(path)
            .ok_or(PackError::SelectionChanged)?;
        read_entry(&mut self.zip, *position, MAX_OVERRIDE_ENTRY_BYTES)
    }
}

#[derive(Clone, Debug)]
pub struct PackPlan {
    archive: PackArchive,
    files: Vec<PackFile>,
    overrides: Vec<PackOverride>,
}

/// A provider version and its authenticated, retained archive. Provider version
/// IDs stay separate from the pack's own display version in its index.
#[derive(Clone, Debug)]
pub struct ResolvedPack {
    pub canonical_id: CanonicalId,
    pub version_id: String,
    pub name: String,
    pub archive: PackArchive,
}

/// A pack read from a file. Its identity is the archive's SHA-512, so the
/// same bytes resolve to the same pack again from a stored copy.
pub fn read_local_pack(bytes: impl Into<Arc<[u8]>>) -> PackResult<ResolvedPack> {
    let bytes = bytes.into();
    let hash = hex::encode(Sha512::digest(bytes.as_ref()));
    let archive = PackArchive::read(bytes)?;
    archive.check_local()?;
    Ok(ResolvedPack {
        canonical_id: CanonicalId::for_project(ProviderId::Local, &hash),
        version_id: hash,
        name: archive.index().name.clone(),
        archive,
    })
}

/// File-imported packs awaiting instance creation, newest first. Count and
/// archive bytes are bounded; an evicted pack must be chosen again.
#[derive(Clone, Default)]
pub(crate) struct LocalPacks(Arc<Mutex<VecDeque<ResolvedPack>>>);

impl LocalPacks {
    pub(crate) fn retain(&self, pack: ResolvedPack) {
        let mut packs = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        packs.retain(|retained| retained.canonical_id != pack.canonical_id);
        packs.push_front(pack);
        let mut bytes = 0u64;
        let keep = packs
            .iter()
            .take(MAX_RETAINED_LOCAL_PACKS)
            .take_while(|pack| {
                bytes += pack.archive.bytes.len() as u64;
                bytes <= MAX_PACK_ARCHIVE_BYTES
            })
            .count();
        packs.truncate(keep);
    }

    pub(crate) fn get(&self, canonical_id: &CanonicalId) -> Option<ResolvedPack> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .find(|pack| &pack.canonical_id == canonical_id)
            .cloned()
    }
}

/// Queue admission resolves only bounded provider metadata. Archive transfer
/// and authenticated planning remain accepted work, not request-owned effects.
/// Which modpack version to resolve.
pub enum PackVersion<'a> {
    /// A version the user or a retained plan already chose.
    Exact(&'a str),
    /// The default version among those matching a filter; an empty filter matches every version.
    Newest(&'a LoaderGameFilter),
}

pub async fn resolve_pack_version(
    service: &ContentService,
    canonical_id: &CanonicalId,
    version: PackVersion<'_>,
) -> PackResult<(CanonicalContent, ContentVersion)> {
    let detail = service
        .detail(canonical_id)
        .await
        .map_err(|_| PackError::Provider)?;
    if detail.content.kind != ContentKind::Modpack {
        return Err(PackError::Unsupported);
    }
    // detail() already validates the canonical project and exact version IDs.
    let version = match version {
        PackVersion::Exact(id) => {
            pick_version(&detail.versions, Some(id)).ok_or(PackError::SelectionChanged)?
        }
        PackVersion::Newest(filter) => {
            pick_filtered_version(&detail.versions, filter).ok_or(PackError::NoMatchingVersion)?
        }
    }
    .clone();
    if version.dependencies.iter().any(|dependency| {
        dependency.kind == DependencyKind::Required
            && dependency.project_id.is_none()
            && dependency.version_id.is_none()
    }) {
        return Err(PackError::Invalid(
            "required dependency could not be identified",
        ));
    }
    Ok((detail.content, version))
}

/// Resolve and authenticate the archive before deriving loader requirements or
/// selectable files.
pub async fn resolve_pack(
    service: &ContentService,
    canonical_id: &CanonicalId,
    version: PackVersion<'_>,
    cancellation: &CancellationToken,
) -> PackResult<ResolvedPack> {
    let (content, version) = resolve_pack_version(service, canonical_id, version).await?;
    let file = version.primary_file().ok_or(PackError::SelectionChanged)?;
    validate_download_url(&file.url)?;
    if file.size == Some(0) {
        return Err(PackError::Integrity);
    }
    let want = Want::new(&file.url, MAX_PACK_ARCHIVE_BYTES)
        .size(file.size)
        .hash(published_hash(
            file.sha512.as_deref(),
            file.sha1.as_deref(),
        )?);
    let bytes = download(&want, cancellation).await?;
    let archive = PackArchive::read(bytes)?;
    Ok(ResolvedPack {
        canonical_id: content.canonical_id,
        version_id: version.id.clone(),
        name: content.title,
        archive,
    })
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct ModpackFileOption {
    pub selection_id: String,
    pub filename: String,
    pub kind: ContentKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<u64>,
    pub title: String,
    pub compatible: bool,
    /// This is a mod or needs one of the pack, so it comes with the new game.
    pub needs_loader: bool,
    /// The destination is occupied, or this exact project version is managed.
    pub installed: bool,
    /// The managed version of the same project when it differs from the pack's.
    /// Choosing the file then updates that project deliberately.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installed_version_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct ModpackFilesPlan {
    pub canonical_id: CanonicalId,
    pub version_id: String,
    pub name: String,
    pub minecraft: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub loader: Option<String>,
    /// The game that a plain instance gets with the mods of this pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub new_game: Option<Game>,
    pub files: Vec<ModpackFileOption>,
}

/// One file of a pack that an instance can hold on its own.
#[derive(Clone, Debug)]
pub(crate) struct PreviewFile {
    option: ModpackFileOption,
    file: PackFile,
    identity: Option<VersionIdentity>,
}

impl PreviewFile {
    pub(super) fn is_mod(&self) -> bool {
        self.option.kind == ContentKind::Mod
    }

    fn can_be_added(&self) -> bool {
        self.option.compatible && !self.option.installed
    }

    fn needs(&self, other: &Self) -> bool {
        let (Some(identity), Some(other)) = (&self.identity, &other.identity) else {
            return false;
        };
        identity.dependencies.iter().any(|dependency| {
            dependency.kind == DependencyKind::Required
                && match &dependency.project_id {
                    Some(project) => *project == other.project_id,
                    None => dependency.version_id.as_ref() == Some(&other.version_id),
                }
        })
    }

    /// The file exactly as the pack names it.
    pub(crate) async fn planned(
        self,
        cancel: &CancellationToken,
    ) -> Result<PlannedFile, MutationError> {
        let identity = self.identity.ok_or(PackError::SelectionChanged)?;
        let mut file = self.file.authenticated_file(cancel).await?;
        file.size = identity.size.or(file.size);
        Ok(PlannedFile::new(
            CanonicalId::for_project(identity.provider, &identity.project_id),
            identity.provider,
            identity.project_id,
            identity.version_id,
            self.option.kind,
            file,
            identity.dependencies,
            Some(self.option.title),
        )?)
    }
}

/// Eligibility and file identity are retained privately; a wire request cannot
/// submit compatibility flags or promote a config path into a selectable mod.
#[derive(Clone, Debug)]
pub struct PackFilePreview {
    pack: ResolvedPack,
    pub(super) new_game: Option<Game>,
    files: Vec<PreviewFile>,
}

impl PackFilePreview {
    pub fn snapshot(&self) -> ModpackFilesPlan {
        let index = self.pack.archive.index();
        ModpackFilesPlan {
            canonical_id: self.pack.canonical_id.clone(),
            version_id: self.pack.version_id.clone(),
            name: index.name.clone(),
            minecraft: index.minecraft.clone(),
            loader: index
                .loader
                .as_ref()
                .map(|l| l.component_id.short_key().to_string()),
            new_game: self.new_game.clone(),
            files: (0..self.files.len())
                .map(|index| ModpackFileOption {
                    needs_loader: (self.with_needs(vec![index]).iter())
                        .any(|index| self.files[*index].is_mod()),
                    ..self.files[index].option.clone()
                })
                .collect(),
        }
    }

    /// The chosen files, and the files of the pack that they need and the
    /// instance does not have. As in a new instance, the pack decides what
    /// belongs together: a need that it does not meet itself stops nothing.
    pub(crate) fn select(&self, selection_ids: &[String]) -> PackResult<Vec<PreviewFile>> {
        validate_selection_ids(selection_ids)?;
        if selection_ids.is_empty() {
            return Err(PackError::SelectionChanged);
        }
        let chosen = selection_ids
            .iter()
            .map(|id| {
                self.files
                    .iter()
                    .position(|file| &file.option.selection_id == id && file.can_be_added())
                    .ok_or(PackError::SelectionChanged)
            })
            .collect::<PackResult<Vec<_>>>()?;
        let files = self.with_needs(chosen).into_iter();
        Ok(files.map(|index| self.files[index].clone()).collect())
    }

    fn with_needs(&self, mut chosen: Vec<usize>) -> Vec<usize> {
        let mut next = 0;
        while let Some(&index) = chosen.get(next) {
            next += 1;
            for (other, file) in self.files.iter().enumerate() {
                if file.can_be_added()
                    && file.option.installed_version_id.is_none()
                    && self.files[index].needs(file)
                    && !chosen.contains(&other)
                {
                    chosen.push(other);
                }
            }
        }
        chosen
    }
}

/// `occupied_paths` comes from the admitted instance inventory. It includes
/// enabled, disabled and alias variants; missing ownership never means absent.
/// `installed` maps live managed projects to their version, so a pack member
/// is recognised by project identity even under another filename.
pub async fn preview_files(
    service: &ContentService,
    pack: ResolvedPack,
    target: &ResolutionTarget,
    occupied_paths: &[String],
    installed: &HashMap<CanonicalId, String>,
) -> PackResult<PackFilePreview> {
    let index = pack.archive.index();
    let mut hashes = index
        .files
        .iter()
        .filter(|file| file.kind().is_some())
        .filter_map(|f| f.sha512.clone())
        .collect::<Vec<_>>();
    hashes.sort();
    hashes.dedup();
    let identities = service
        .identify(&hashes)
        .await
        .map_err(|_| PackError::Provider)?;
    let mut projects = identities
        .values()
        .map(|identity| CanonicalId::for_project(identity.provider, &identity.project_id))
        .collect::<Vec<_>>();
    projects.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    projects.dedup();
    let metadata = service
        .metadata(&projects)
        .await
        .map_err(|_| PackError::Provider)?;
    let occupied = occupied_paths
        .iter()
        .map(|path| {
            let path =
                PortableRelativePath::new_exact(path).map_err(|_| PackError::SelectionChanged)?;
            let key = path.key().as_str().to_string();
            Ok(key.strip_suffix(".disabled").unwrap_or(&key).to_string())
        })
        .collect::<PackResult<HashSet<_>>>()?;
    let made_for_target = index.minecraft == target.game_version
        && target.loader
            == index
                .loader
                .as_ref()
                .map_or("", |loader| loader.component_id.short_key());
    let mut files = Vec::new();
    for file in &index.files {
        let Some(kind) = file.kind() else { continue };
        let identity = file.sha512.as_ref().and_then(|hash| identities.get(hash));
        let project = identity
            .map(|identity| CanonicalId::for_project(identity.provider, &identity.project_id));
        let metadata = project.as_ref().and_then(|project| metadata.get(project));
        // A pack for this very game knows better than the labels of its files.
        let compatible = (kind != ContentKind::Mod || target.supports_mods)
            && identity.is_some_and(|identity| {
                made_for_target
                    || (identity.game_versions.contains(&target.game_version)
                        && (kind != ContentKind::Mod || identity.loaders.contains(&target.loader))
                        && metadata.is_some_and(|metadata| metadata.kind == kind))
            });
        let filename = bounded_text(file.filename(), "Pack file");
        let title = metadata
            .map(|metadata| metadata.title.as_str())
            .or_else(|| identity.and_then(|identity| identity.title.as_deref()))
            .unwrap_or(&filename);
        let managed_version = project.as_ref().and_then(|project| installed.get(project));
        let same_version = managed_version
            .zip(identity)
            .is_some_and(|(managed, identity)| managed == &identity.version_id);
        files.push(PreviewFile {
            option: ModpackFileOption {
                selection_id: file_selection_id(
                    &pack.canonical_id,
                    &pack.version_id,
                    &file.path,
                    pack.archive.fingerprint(),
                ),
                filename: filename.clone(),
                kind,
                size: file.size,
                title: bounded_text(title, "Pack file"),
                compatible,
                needs_loader: false,
                installed: same_version || occupied.contains(&destination_key(&file.path)),
                installed_version_id: managed_version.filter(|_| !same_version).cloned(),
            },
            file: file.clone(),
            identity: identity.cloned(),
        });
    }
    files.sort_by_key(|file| file.option.title.to_lowercase());
    Ok(PackFilePreview {
        pack,
        new_game: None,
        files,
    })
}

pub fn file_selection_id(
    pack: &CanonicalId,
    version: &str,
    path: &str,
    archive_fingerprint: &str,
) -> String {
    let mut digest = Sha256::new();
    for value in [
        b"axial.modpack-file-selection.v1".as_slice(),
        pack.as_str().as_bytes(),
        version.as_bytes(),
        path.as_bytes(),
        archive_fingerprint.as_bytes(),
    ] {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value);
    }
    format!("mpf1-{}", hex::encode(digest.finalize()))
}

pub fn validate_selection_ids(ids: &[String]) -> PackResult<()> {
    let unique = ids.iter().collect::<HashSet<_>>();
    if unique.len() != ids.len()
        || ids.iter().any(|id| {
            id.len() != 69
                || !id.strip_prefix("mpf1-").is_some_and(|digest| {
                    digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
        })
    {
        return Err(PackError::SelectionChanged);
    }
    Ok(())
}

impl PackPlan {
    pub fn index(&self) -> &PackIndex {
        self.archive.index()
    }
    pub fn fingerprint(&self) -> &str {
        self.archive.fingerprint()
    }
    pub fn files(&self) -> &[PackFile] {
        &self.files
    }
    pub fn destinations(&self) -> Vec<&str> {
        self.files
            .iter()
            .map(|f| f.path.as_str())
            .chain(self.overrides.iter().map(|f| f.path.as_str()))
            .collect()
    }

    pub(crate) fn overrides(&self) -> impl Iterator<Item = (&str, u64, &str)> {
        self.overrides
            .iter()
            .map(|source| (source.path.as_str(), source.size, source.sha512.as_str()))
    }

    pub(crate) fn open_overrides(&self) -> PackResult<Overrides> {
        let overrides = self.overrides.iter();
        Ok(Overrides {
            zip: zip::ZipArchive::new(Cursor::new(self.archive.bytes.clone()))
                .map_err(|_| PackError::Invalid("retained archive became unreadable"))?,
            positions: overrides
                .map(|source| (source.path.clone(), source.archive_index))
                .collect(),
        })
    }
}

pub fn parse_pack_index(raw: &str) -> PackResult<PackIndex> {
    if raw.len() as u64 > MAX_INDEX_BYTES {
        return Err(PackError::TooLarge);
    }
    let dto: dto::Index =
        serde_json::from_str(raw).map_err(|_| PackError::Invalid("index JSON is invalid"))?;
    if dto.format_version > 1 || dto.game.as_deref().is_some_and(|g| g != "minecraft") {
        return Err(PackError::Unsupported);
    }
    let minecraft = dto
        .dependencies
        .get("minecraft")
        .ok_or(PackError::Invalid("Minecraft version is missing"))?
        .clone();
    validate_coordinate(&minecraft)?;
    let mut loader = None;
    for (name, kind) in [
        ("fabric-loader", LoaderComponentId::Fabric),
        ("quilt-loader", LoaderComponentId::Quilt),
        ("neoforge", LoaderComponentId::NeoForge),
        ("forge", LoaderComponentId::Forge),
    ] {
        if let Some(version) = dto.dependencies.get(name) {
            validate_coordinate(version)?;
            if loader
                .replace(PackLoader {
                    component_id: kind,
                    version: version.clone(),
                })
                .is_some()
            {
                return Err(PackError::Invalid("multiple loader declarations"));
            }
        }
    }
    // Unknown loader declarations cannot silently become Vanilla.
    if dto.dependencies.keys().any(|key| {
        !matches!(
            key.as_str(),
            "minecraft" | "fabric-loader" | "quilt-loader" | "neoforge" | "forge"
        )
    }) {
        return Err(PackError::Unsupported);
    }
    if dto.files.len() > MAX_INDEX_FILES {
        return Err(PackError::TooLarge);
    }
    let mut declared_bytes = 0u64;
    let mut files = Vec::new();
    for file in dto.files {
        if file.env.as_ref().and_then(|e| e.client.as_deref()) == Some("unsupported") {
            continue;
        }
        validate_pack_path(&file.path)?;
        let sha1 = validate_hash(file.hashes.sha1, 40)?;
        let sha512 = validate_hash(file.hashes.sha512, 128)?;
        if sha1.is_none() && sha512.is_none() {
            return Err(PackError::Invalid("file has no integrity hash"));
        }
        if let Some(size) = file.file_size {
            declared_bytes = declared_bytes.saturating_add(size);
            if size > MAX_PACK_FILE_BYTES || declared_bytes > MAX_INDEX_DOWNLOAD_BYTES {
                return Err(PackError::TooLarge);
            }
        }
        // Prefer a mirror on a permitted host, so a file-imported pack can
        // list other mirrors as long as one of them is allowed.
        let urls = file
            .downloads
            .iter()
            .filter_map(|url| validate_download_url(url).ok())
            .map(|url| url.to_string())
            .collect::<Vec<_>>();
        let url = urls
            .iter()
            .find(|url| allowed_local_host(url))
            .or(urls.first())
            .ok_or(PackError::Invalid("file has no public HTTPS download"))?
            .clone();
        let file = PackFile {
            path: file.path,
            url,
            sha1,
            sha512,
            size: file.file_size,
        };
        // Some packs name a file twice.
        if !files.contains(&file) {
            files.push(file);
        }
    }
    validate_destinations(files.iter().map(|file| file.path.as_str()))?;
    Ok(PackIndex {
        name: bounded_text(&dto.name, "Modpack"),
        version: dto.version_id,
        minecraft,
        loader,
        files,
    })
}

fn inspect_overrides<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> PackResult<Vec<PackOverride>> {
    let mut overrides = Vec::<PackOverride>::new();
    let mut positions = HashMap::<String, (usize, &str)>::new();
    let mut total_bytes = 0u64;
    for root in ["overrides", "client-overrides"] {
        let prefix = format!("{root}/");
        for archive_index in 0..zip.len() {
            let entry = zip
                .by_index(archive_index)
                .map_err(|_| PackError::Invalid("unreadable override entry"))?;
            let name = entry
                .name()
                .map_err(|_| PackError::Invalid("unreadable override entry"))?;
            let Some(path) = name.strip_prefix(&prefix).map(str::to_string) else {
                continue;
            };
            if entry.is_dir() {
                if !path.is_empty() {
                    validate_pack_path(path.trim_end_matches('/'))?;
                }
                continue;
            }
            if !regular_entry(&entry) {
                return Err(PackError::Invalid("override is not a regular file"));
            }
            validate_pack_path(&path)?;
            let declared_size = entry.size();
            drop(entry);
            if declared_size > MAX_OVERRIDE_ENTRY_BYTES
                || total_bytes.saturating_add(declared_size) > MAX_OVERRIDE_TOTAL_BYTES
            {
                return Err(PackError::TooLarge);
            }
            let bytes = read_entry(
                zip,
                archive_index,
                MAX_OVERRIDE_ENTRY_BYTES.min(MAX_OVERRIDE_TOTAL_BYTES - total_bytes),
            )?;
            total_bytes += bytes.len() as u64;
            let key = path_key(&path);
            let position = match positions.get(&key) {
                None => overrides.len(),
                Some((position, previous))
                    if *previous == "overrides"
                        && root == "client-overrides"
                        && overrides[*position].path == path =>
                {
                    *position
                }
                Some(_) => return Err(PackError::Conflict(path)),
            };
            positions.insert(key, (position, root));
            let source = PackOverride {
                path,
                archive_index,
                size: bytes.len() as u64,
                sha512: hex::encode(Sha512::digest(&bytes)),
            };
            if position == overrides.len() {
                overrides.push(source);
            } else {
                overrides[position] = source;
            }
        }
    }
    validate_destinations(overrides.iter().map(|source| source.path.as_str()))?;
    Ok(overrides)
}

fn regular_entry<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> bool {
    !entry.is_dir()
        && entry
            .unix_mode()
            .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
}

fn read_entry<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    position: usize,
    limit: u64,
) -> PackResult<Vec<u8>> {
    let mut entry = zip
        .by_index(position)
        .map_err(|_| PackError::Invalid("archive entry is missing"))?;
    if !regular_entry(&entry) {
        return Err(PackError::Invalid("archive entry is not a regular file"));
    }
    if entry.size() > limit {
        return Err(PackError::TooLarge);
    }
    let declared = entry.size();
    let mut bytes = Vec::new();
    (&mut entry)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PackError::Invalid("archive entry could not be read"))?;
    if bytes.len() as u64 > limit {
        return Err(PackError::TooLarge);
    }
    if bytes.len() as u64 != declared {
        return Err(PackError::Integrity);
    }
    Ok(bytes)
}

fn validate_hash(value: Option<String>, len: usize) -> PackResult<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    if value.len() != len || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PackError::Invalid("integrity hash is invalid"));
    }
    Ok(Some(value.to_ascii_lowercase()))
}

fn validate_coordinate(value: &str) -> PackResult<()> {
    if value.is_empty()
        || value.len() > 512
        || value != value.trim()
        || value.chars().any(char::is_control)
    {
        return Err(PackError::Invalid(
            "loader or Minecraft coordinate is invalid",
        ));
    }
    Ok(())
}

pub(crate) fn validate_pack_path(value: &str) -> PackResult<PortableRelativePath> {
    let path = PortableRelativePath::new_exact(value)
        .map_err(|_| PackError::Invalid("file uses an invalid portable path"))?;
    if value.split('/').count() > 64 {
        return Err(PackError::Invalid("file path is too deeply nested"));
    }
    let first = value.split('/').next().expect("portable path is nonempty");
    let first = PortableFileName::new_exact(first).expect("portable component");
    let key = first.key();
    let managed = matches!(key.as_str(), "mods" | "resourcepacks" | "shaderpacks");
    if managed && first.as_str() != key.as_str() {
        return Err(PackError::Invalid(
            "managed directory spelling is not canonical",
        ));
    }
    // A pack may bring a file switched off, as the player would leave it.
    let name = path.file_name();
    let enabled = name.as_str().strip_suffix(".disabled");
    if content_kind(value).is_some()
        && ManagedContentFileName::new_exact(enabled.unwrap_or(name.as_str())).is_err()
    {
        return Err(PackError::Invalid("managed file name is reserved"));
    }
    if managed_content_name_is_reserved(&first) {
        return Err(PackError::Invalid("launcher metadata paths are reserved"));
    }
    Ok(path)
}

/// Nested files are pack payloads, never direct managed mod ownership.
fn content_kind(path: &str) -> Option<ContentKind> {
    match path.rsplit_once('/')?.0 {
        "mods" => Some(ContentKind::Mod),
        "resourcepacks" => Some(ContentKind::ResourcePack),
        "shaderpacks" => Some(ContentKind::ShaderPack),
        _ => None,
    }
}

/// The same for a mod or pack that is switched on and one that is switched off.
fn destination_key(path: &str) -> String {
    let key = path_key(path);
    match key.strip_suffix(".disabled") {
        Some(enabled) if content_kind(path).is_some() => enabled.into(),
        _ => key,
    }
}

fn path_key(value: &str) -> String {
    PortableRelativePath::new_exact(value)
        .expect("validated portable path")
        .key()
        .as_str()
        .to_string()
}

pub(crate) fn validate_destinations<'a>(
    destinations: impl IntoIterator<Item = &'a str>,
) -> PackResult<()> {
    let mut keys = BTreeMap::new();
    for destination in destinations {
        validate_pack_path(destination)?;
        let key = destination_key(destination);
        if keys.insert(key, destination).is_some() {
            return Err(PackError::Conflict(destination.into()));
        }
    }
    for (key, destination) in &keys {
        let mut parent = key.as_str();
        while let Some((next, _)) = parent.rsplit_once('/') {
            if keys.contains_key(next) {
                return Err(PackError::Conflict((*destination).into()));
            }
            parent = next;
        }
    }
    Ok(())
}

fn bounded_text(value: &str, fallback: &str) -> String {
    let value = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect::<String>();
    if value.is_empty() {
        fallback.into()
    } else {
        value
    }
}

fn allowed_local_host(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        url.port().is_none()
            && matches!(url.host(), Some(Host::Domain(domain)) if LOCAL_DOWNLOAD_HOSTS.contains(&domain))
    })
}

pub fn validate_download_url(raw: &str) -> PackResult<Url> {
    let url = Url::parse(raw).map_err(|_| PackError::Invalid("download URL is invalid"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(PackError::Invalid("downloads require a public HTTPS URL"));
    }
    if !matches!(url.host(), Some(Host::Domain(domain))
        if domain.contains('.') && !domain.ends_with(".localhost") && !domain.ends_with(".local"))
    {
        return Err(PackError::Invalid("download destination is not public"));
    }
    Ok(url)
}

mod dto {
    use super::*;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Index {
        #[serde(default)]
        pub format_version: u32,
        pub game: Option<String>,
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub version_id: String,
        #[serde(default)]
        pub dependencies: BTreeMap<String, String>,
        #[serde(default)]
        pub files: Vec<IndexFile>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct IndexFile {
        pub path: String,
        #[serde(default)]
        pub hashes: Hashes,
        pub env: Option<Env>,
        #[serde(default)]
        pub downloads: Vec<String>,
        pub file_size: Option<u64>,
    }
    #[derive(Default, Deserialize)]
    pub struct Hashes {
        pub sha1: Option<String>,
        pub sha512: Option<String>,
    }
    #[derive(Deserialize)]
    pub struct Env {
        pub client: Option<String>,
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::ProviderId;
    use super::*;
    use std::io::Write;

    fn archive(index: serde_json::Value, extras: &[(&str, &[u8])]) -> PackResult<PackArchive> {
        archive_with_directories(index, &[], extras)
    }

    fn archive_with_directories(
        index: serde_json::Value,
        directories: &[&str],
        extras: &[(&str, &[u8])],
    ) -> PackResult<PackArchive> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(INDEX_FILE, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(&serde_json::to_vec(&index).unwrap())
            .unwrap();
        for name in directories {
            writer
                .add_directory(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
        }
        for (name, bytes) in extras {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        PackArchive::read(writer.finish().unwrap().into_inner())
    }

    #[test]
    fn client_overrides_win_and_server_overrides_are_never_adopted() {
        let archive = archive_with_directories(
            serde_json::json!({"formatVersion":1,"game":"minecraft","name":"Directory fixture",
                "versionId":"1","dependencies":{"minecraft":"1.21.4"},"files":[]}),
            &[
                "overrides/",
                "overrides/config/",
                "client-overrides/",
                "client-overrides/config/",
                "server-overrides/",
                "server-overrides/config/",
            ],
            &[
                ("overrides/config/settings.txt", b"common"),
                ("client-overrides/config/settings.txt", b"client"),
                ("server-overrides/config/server.txt", b"server"),
            ],
        )
        .expect("explicit ZIP directory entries are not pack payloads");
        let plan = archive.plan_all(true).unwrap();
        assert_eq!(plan.destinations(), vec!["config/settings.txt"]);
        assert_eq!(
            plan.open_overrides()
                .unwrap()
                .read("config/settings.txt")
                .unwrap(),
            b"client"
        );
        assert!(archive.plan_all(false).unwrap().destinations().is_empty());
    }

    #[test]
    fn overrides_refuse_unsafe_reserved_and_conflicting_paths() {
        let index = serde_json::json!({"dependencies":{"minecraft":"1.21.4"}});
        for directory in ["overrides/../", "overrides//", "client-overrides/../../"] {
            assert!(matches!(
                archive_with_directories(index.clone(), &[directory], &[]),
                Err(PackError::Invalid(_))
            ));
        }
        for path in [
            "overrides/../escape.txt",
            "client-overrides/config//bad.txt",
        ] {
            assert!(matches!(
                archive(index.clone(), &[(path, b"unsafe")]),
                Err(PackError::Invalid(_))
            ));
        }
        for reserved in ["overrides/axial.content.json", "overrides/mods/CON.jar"] {
            assert!(archive(index.clone(), &[(reserved, b"unsafe")]).is_err());
        }
        for extras in [
            [
                ("overrides/config/A.txt", b"a".as_slice()),
                ("overrides/config/a.txt", b"b"),
            ],
            [
                ("overrides/config", b"a".as_slice()),
                ("overrides/config/settings.txt", b"b"),
            ],
        ] {
            assert!(matches!(
                archive(index.clone(), &extras),
                Err(PackError::Conflict(_))
            ));
        }
    }

    #[tokio::test]
    async fn an_old_pack_without_sizes_is_read_once_to_learn_them() {
        let bytes = b"pack payload";
        let server = crate::testing::Server::start(vec![crate::testing::Reply::ok(*bytes)]);
        let mut file = PackFile {
            path: "config/nested/data.bin".into(),
            url: "https://offline-fixture.invalid/data.bin".into(),
            size: Some(bytes.len() as u64),
            sha512: Some(hex::encode(Sha512::digest(bytes))),
            sha1: Some(hex::encode(sha1::Sha1::digest(bytes))),
        };
        let cancel = CancellationToken::new();
        let complete = file.authenticated_file(&cancel).await.unwrap();
        file.url = server.url("/data.bin");
        file.sha512 = None;
        file.size = None;
        let learned = file.authenticated_file(&cancel).await.unwrap();
        assert_eq!(learned.filename, "data.bin");
        assert_eq!(learned.size, complete.size);
        assert_eq!(learned.sha512, complete.sha512);
        cancel.cancel();
        assert!(matches!(
            file.authenticated_file(&cancel).await,
            Err(PackError::Cancelled)
        ));
    }

    #[test]
    fn chosen_files_bring_what_they_need_from_the_pack_and_nothing_else() {
        let file = |name: &str, needs: &[&str]| PreviewFile {
            option: ModpackFileOption {
                selection_id: format!("mpf1-{}", hex::encode(Sha256::digest(name))),
                filename: format!("{name}.jar"),
                kind: ContentKind::Mod,
                size: Some(1),
                title: name.into(),
                compatible: true,
                needs_loader: false,
                installed: false,
                installed_version_id: None,
            },
            file: PackFile {
                path: format!("mods/{name}.jar"),
                url: format!("https://cdn.example.com/{name}.jar"),
                sha1: None,
                sha512: None,
                size: Some(1),
            },
            identity: serde_json::from_value(serde_json::json!({
                "provider":"modrinth", "project_id":name, "version_id":format!("{name}-1"),
                "dependencies": needs.iter().map(|need| serde_json::json!({
                    "project_id":need, "version_id":"another", "kind":"required",
                })).collect::<Vec<_>>(),
            }))
            .unwrap(),
        };
        let mut present = file("present", &[]);
        present.option.installed_version_id = Some("present-0".into());
        let preview = PackFilePreview {
            pack: ResolvedPack {
                canonical_id: CanonicalId("modrinth:pack".into()),
                version_id: "1".into(),
                name: "Pack".into(),
                archive: archive(
                    serde_json::json!({"dependencies":{"minecraft":"1.21.4"},"files":[]}),
                    &[],
                )
                .unwrap(),
            },
            new_game: None,
            files: vec![
                file("library", &["core"]),
                file("core", &["library", "not-in-the-pack"]),
                file("mod", &["library", "present"]),
                file("other", &[]),
                present,
            ],
        };
        let chosen = preview
            .select(&[preview.files[2].option.selection_id.clone()])
            .unwrap();
        let titles = chosen.iter().map(|file| file.option.title.as_str());
        assert_eq!(titles.collect::<Vec<_>>(), ["mod", "library", "core"]);
    }

    fn local(files: serde_json::Value) -> PackResult<ResolvedPack> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(INDEX_FILE, zip::write::SimpleFileOptions::default())
            .unwrap();
        let index = serde_json::json!({"formatVersion":1,"game":"minecraft","name":"Private",
            "versionId":"1.0","dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.10"},
            "files":files});
        writer
            .write_all(&serde_json::to_vec(&index).unwrap())
            .unwrap();
        writer
            .start_file(
                "overrides/config/a.txt",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"defaults").unwrap();
        read_local_pack(writer.finish().unwrap().into_inner())
    }

    fn member(path: &str, downloads: &[&str]) -> serde_json::Value {
        serde_json::json!({"path":path, "hashes":{"sha1":"a".repeat(40), "sha512":"b".repeat(128)},
            "env":{"client":"required","server":"optional"}, "downloads":downloads, "fileSize":4})
    }

    #[test]
    fn local_pack_identity_is_the_archive_sha512_and_requires_permitted_hosts() {
        let pack = local(serde_json::json!([
            member("mods/a.jar", &["https://cdn.modrinth.com/data/a/a.jar"]),
            member(
                "mods/b.jar",
                &[
                    "https://mirror.example.com/b.jar",
                    "https://github.com/owner/repo/releases/download/v1/b.jar"
                ]
            ),
            member(
                "resourcepacks/c.zip",
                &["https://raw.githubusercontent.com/o/r/main/c.zip"]
            ),
            member(
                "shaderpacks/d.zip",
                &["https://gitlab.com/o/r/-/raw/main/d.zip"]
            ),
        ]))
        .unwrap();
        let hash = pack.canonical_id.project_id().to_string();
        assert_eq!(pack.canonical_id.as_str(), format!("local:{hash}"));
        assert_eq!(pack.canonical_id.provider(), Some(ProviderId::Local));
        assert_eq!((hash.len(), &pack.version_id), (128, &hash));
        assert_eq!(
            hash,
            hex::encode(Sha512::digest(pack.archive.bytes().as_ref()))
        );
        assert_eq!(pack.name, "Private");
        let index = pack.archive.index();
        assert_eq!(
            (index.minecraft.as_str(), index.version.as_str()),
            ("1.21.1", "1.0")
        );
        assert_eq!(
            index
                .loader
                .as_ref()
                .map(|l| (l.component_id, l.version.as_str())),
            Some((LoaderComponentId::Fabric, "0.16.10"))
        );
        // A permitted mirror wins over an earlier unpermitted one.
        assert_eq!(
            index.files[1].url,
            "https://github.com/owner/repo/releases/download/v1/b.jar"
        );
        assert_eq!(pack.archive.plan_all(true).unwrap().destinations().len(), 5);

        for downloads in [
            &["https://cdn.example.com/a.jar"][..],
            &["https://cdn.modrinth.com.example.com/a.jar"],
            &["https://cdn.modrinth.com:8443/a.jar"],
            &["https://evil.github.com/a.jar"],
        ] {
            assert!(
                matches!(
                    local(serde_json::json!([member("mods/a.jar", downloads)])),
                    Err(PackError::DisallowedHost)
                ),
                "{downloads:?}"
            );
        }
        assert!(matches!(
            local(serde_json::json!([member(
                "mods/a.jar",
                &["http://cdn.modrinth.com/a.jar"]
            )])),
            Err(PackError::Invalid(_))
        ));
    }

    #[test]
    fn local_pack_index_is_validated_strictly_and_bounded() {
        let allowed = ["https://cdn.modrinth.com/data/a/a.jar"];
        for field in ["sha1", "sha512"] {
            let mut file = member("mods/a.jar", &allowed);
            file["hashes"].as_object_mut().unwrap().remove(field);
            assert!(matches!(
                local(serde_json::json!([file])),
                Err(PackError::Invalid(_))
            ));
        }
        let mut file = member("mods/a.jar", &allowed);
        file.as_object_mut().unwrap().remove("fileSize");
        assert!(matches!(
            local(serde_json::json!([file])),
            Err(PackError::Invalid(_))
        ));
        let mut file = member("mods/a.jar", &allowed);
        file["hashes"]["sha512"] = "z".repeat(128).into();
        assert!(matches!(
            local(serde_json::json!([file])),
            Err(PackError::Invalid(_))
        ));
        for path in [
            "/mods/a.jar",
            "../a.jar",
            "mods/../../a.jar",
            "mods\\a.jar",
            "axial.content.json",
            ".axial-pack-setup.mrpack",
            "mods/a.jar.disabled.disabled",
        ] {
            assert!(
                local(serde_json::json!([member(path, &allowed)])).is_err(),
                "{path}"
            );
        }
        // Some packs name the same file twice.
        let twice = member("mods/a.jar", &allowed);
        let pack = local(serde_json::json!([twice.clone(), twice])).unwrap();
        assert_eq!(pack.archive.index().files.len(), 1);
        // Client-unsupported members are not installed.
        let mut server = member("mods/server.jar", &["https://cdn.example.com/s.jar"]);
        server["env"]["client"] = "unsupported".into();
        assert!(
            local(serde_json::json!([server]))
                .unwrap()
                .archive
                .index()
                .files
                .is_empty()
        );

        let many = (0..=MAX_INDEX_FILES)
            .map(|n| member(&format!("config/{n}.txt"), &allowed))
            .collect::<Vec<_>>();
        assert!(matches!(local(many.into()), Err(PackError::TooLarge)));
        let mut huge = member("mods/a.jar", &allowed);
        huge["fileSize"] = (MAX_PACK_FILE_BYTES + 1).into();
        assert!(matches!(
            local(serde_json::json!([huge])),
            Err(PackError::TooLarge)
        ));
        let total = (0..9)
            .map(|n| {
                let mut file = member(&format!("mods/{n}.jar"), &allowed);
                file["fileSize"] = MAX_PACK_FILE_BYTES.into();
                file
            })
            .collect::<Vec<_>>();
        assert!(matches!(local(total.into()), Err(PackError::TooLarge)));
        for index in [
            serde_json::json!({"formatVersion":2,"dependencies":{"minecraft":"1.21.1"}}),
            serde_json::json!({"game":"other","dependencies":{"minecraft":"1.21.1"}}),
            serde_json::json!({"dependencies":{"minecraft":"1.21.1","unknown-loader":"1"}}),
        ] {
            assert!(matches!(archive(index, &[]), Err(PackError::Unsupported)));
        }
    }

    #[test]
    fn retained_local_packs_are_bounded_newest_first() {
        let packs = LocalPacks::default();
        let created = (0..3)
            .map(|n| {
                local(serde_json::json!([member(
                    &format!("mods/{n}.jar"),
                    &["https://cdn.modrinth.com/a.jar"]
                )]))
                .unwrap()
            })
            .collect::<Vec<_>>();
        for pack in &created {
            packs.retain(pack.clone());
        }
        assert!(packs.get(&created[0].canonical_id).is_none());
        assert!(packs.get(&created[1].canonical_id).is_some());
        packs.retain(created[1].clone());
        packs.retain(created[0].clone());
        assert!(packs.get(&created[2].canonical_id).is_none());
        assert!(packs.get(&created[1].canonical_id).is_some());
        assert!(packs.get(&created[0].canonical_id).is_some());
    }

    #[test]
    fn selected_file_ids_bind_the_archive_bytes_not_only_a_provider_version_label() {
        let pack = CanonicalId("modrinth:pack".into());
        let first = file_selection_id(&pack, "v1", "mods/a.jar", &"a".repeat(64));
        let changed = file_selection_id(&pack, "v1", "mods/a.jar", &"b".repeat(64));
        assert_ne!(first, changed);
        validate_selection_ids(&[first]).unwrap();
    }
}
