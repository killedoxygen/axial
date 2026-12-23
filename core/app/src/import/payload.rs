//! What of a foreign game folder comes along, and its copy into a new instance.

use super::{
    Shared,
    outside::{Outside, holds_sign_ins},
};
use crate::{
    content::{
        catalog::ContentService,
        install::MutationError,
        model::ContentKind,
        provenance::MANIFEST_FILE,
        recognise::{LocalFile, recognise},
    },
    files::{PortableName, ScopedDirectory},
    instances::{
        copy::{Copier, CopyBudget, LeaveOut, Room, write_file},
        create::{INITIAL_DIRECTORIES, InstanceService},
        model::{InstanceError, InstanceResult},
    },
    tasks::CancellationToken,
};
use axial_fs::{EntryKind, SyncMode};
use axial_minecraft::portable_path::managed_content_name_key;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, atomic::AtomicU64},
};

const MAX_ENTRIES: usize = 1_000_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024 * 1024;

/// Made again by the game or by mods, or meaningless outside the launcher that
/// wrote it.
const TRANSIENT: [&str; 24] = [
    "logs",
    "crash-reports",
    "debug",
    "natives",
    "server-resource-packs",
    "downloads",
    "webcache",
    "webcache2",
    ".cache",
    ".curseclient",
    ".fabric",
    ".quilt",
    ".mixin.out",
    ".ds_store",
    "thumbs.db",
    "desktop.ini",
    "instance.cfg",
    "instance.json",
    "manifest.json",
    "minecraftinstance.json",
    "modrinth.index.json",
    "profileimage",
    "usercache.json",
    "usernamecache.json",
];

/// Parts of the official launcher's shared folder that belong to every
/// installation.
const SHARED_BY_ALL: [&str; 8] = [
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
    "hotbar.nbt",
    "command_history.txt",
    "resourcepacks",
    "shaderpacks",
];

/// Parts that only an installation with a loader uses.
const SHARED_WITH_MODS: [&str; 4] = ["mods", "config", "defaultconfigs", "kubejs"];

/// Parts that come along once, with the installation that was played last.
const SHARED_ONCE: [&str; 12] = [
    "screenshots",
    "schematics",
    "datapacks",
    "journeymap",
    "xaero",
    "xaerowaypoints",
    "xaeroworldmap",
    "distant_horizons_server_data",
    ".bobby",
    "replay_recordings",
    "replay_videos",
    "emotes",
];

/// What the official launcher itself keeps in the shared folder.
const LAUNCHER_FOLDERS: [&str; 6] = [
    "versions",
    "assets",
    "libraries",
    "runtime",
    "bin",
    "instances",
];

const CONTENT: [ContentKind; 3] = [
    ContentKind::Mod,
    ContentKind::ResourcePack,
    ContentKind::ShaderPack,
];

/// Paths that stayed behind although the player may expect them. Only the first
/// ones are kept by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct LeftBehind {
    pub links: Listed,
    pub unusable_names: Listed,
    pub sign_ins: Listed,
    /// Folders beside the known ones in the official launcher's shared folder.
    pub shared_folders: Listed,
    /// Switched-off copies of a mod that is also there switched on.
    pub repeated_mods: Listed,
    pub unreadable: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Listed {
    pub count: usize,
    pub first: Vec<String>,
}

impl Listed {
    fn add(&mut self, path: &str) {
        self.count += 1;
        if self.first.len() < 3 {
            self.first.push(path.to_owned());
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// Includes the ones that are switched off.
    pub mods: usize,
    pub mods_off: usize,
    pub worlds: usize,
}

/// Everything a new instance is filled with. Nothing here can change the source.
#[derive(Clone)]
pub(crate) struct Payload {
    source: Outside,
    shared: Option<Shared>,
    with_mods: bool,
    manifest: Option<Arc<Vec<u8>>>,
    pub(super) copied: Arc<AtomicU64>,
    pub(super) room: Option<Room>,
    left_behind: Arc<Mutex<LeftBehind>>,
}

impl Payload {
    pub(super) fn new(source: Outside, shared: Option<Shared>, with_mods: bool) -> Self {
        Self {
            source,
            shared,
            with_mods,
            manifest: None,
            copied: Arc::default(),
            room: None,
            left_behind: Arc::default(),
        }
    }

    /// The bytes that `fill` will write.
    pub(super) fn measure(
        &self,
        service: &InstanceService,
        cancel: &CancellationToken,
    ) -> InstanceResult<u64> {
        let mut choice = self.choice()?;
        let source = self.source.directory();
        source
            .observe_validated(|| {
                copier(service, cancel, SyncMode::Full, &mut choice).measure(source, "")
            })
            .map_err(|_| InstanceError::Conflict)?
    }

    pub(crate) fn fill(
        &self,
        service: &InstanceService,
        stage: &ScopedDirectory,
        cancel: &CancellationToken,
    ) -> InstanceResult<()> {
        let mut choice = self.choice()?;
        let mut copier = copier(
            service,
            cancel,
            SyncMode::Before(stage.capability()),
            &mut choice,
        );
        copier.copied = Some(&self.copied);
        copier.room = self.room;
        let copied = copier.tree(self.source.directory(), stage);
        *self
            .left_behind
            .lock()
            .expect("left-behind list lock poisoned") = choice.left_behind;
        copied?;
        for name in INITIAL_DIRECTORIES {
            let name = PortableName::new_exact(name).expect("fixed portable name");
            match stage.open_directory(&name) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    service.fresh_directory(stage, &name)?;
                }
                Err(_) => return Err(InstanceError::DirectoryUnavailable),
            }
        }
        if let Some(manifest) = &self.manifest {
            let name = PortableName::new_exact(MANIFEST_FILE).expect("fixed portable name");
            write_file(service, stage, &name, manifest)?;
        }
        stage
            .capability()
            .sync()
            .map_err(|_| InstanceError::DirectoryUnavailable)
    }

    /// Mods and packs of this instance, hashed for `recognise`.
    pub(super) fn content(&self, cancel: &CancellationToken) -> InstanceResult<Vec<LocalFile>> {
        let mut choice = self.choice()?;
        let mut files = Vec::new();
        for kind in CONTENT {
            let folder = kind.install_subdir().expect("single files have a folder");
            if choice.skip(folder, EntryKind::Directory) {
                continue;
            }
            let Ok(directory) = self.source.folder(folder) else {
                continue;
            };
            let names = directory
                .names(EntryKind::File)
                .map_err(|_| InstanceError::DirectoryUnavailable)?;
            for name in names {
                crate::instances::copy::check_cancel(cancel)?;
                if choice.skip(&format!("{folder}/{name}"), EntryKind::File) {
                    continue;
                }
                let (filename, enabled) = switched(&name);
                let extension = filename.rsplit('.').next().unwrap_or_default();
                if !extension.eq_ignore_ascii_case(if kind == ContentKind::Mod {
                    "jar"
                } else {
                    "zip"
                }) {
                    continue;
                }
                let read = directory
                    .file(&name)
                    .map_err(|_| MutationError::Files)
                    .and_then(|file| LocalFile::read(kind, filename.to_owned(), enabled, &file));
                match read {
                    Ok(file) => files.push(file),
                    // Too large to be managed; it is still copied.
                    Err(MutationError::Capacity) => {}
                    Err(_) => return Err(InstanceError::DirectoryUnavailable),
                }
            }
        }
        Ok(files)
    }

    /// Matches this instance's mods and packs with what Modrinth published.
    /// Returns how many mods stay unknown.
    pub(super) async fn recognise(
        &mut self,
        service: &ContentService,
        files: Vec<LocalFile>,
        cancel: &CancellationToken,
    ) -> Result<usize, MutationError> {
        let mods = files
            .iter()
            .filter(|file| file.kind == ContentKind::Mod)
            .count();
        let manifest = recognise(service, files, cancel).await?;
        let known = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind() == ContentKind::Mod)
            .count();
        if !manifest.is_empty() {
            self.manifest = Some(Arc::new(manifest.encode_managed()?));
        }
        Ok(mods.saturating_sub(known))
    }

    /// What a player counts before anything is copied.
    pub(super) fn count(&self) -> InstanceResult<Counts> {
        let mut choice = self.choice()?;
        let mut counts = Counts::default();
        if !choice.skip("mods", EntryKind::Directory)
            && let Ok(mods) = self.source.folder("mods")
        {
            let names = mods
                .names(EntryKind::File)
                .map_err(|_| InstanceError::DirectoryUnavailable)?;
            for name in names {
                let (jar, enabled) = switched(&name);
                if jar.to_ascii_lowercase().ends_with(".jar")
                    && !choice.skip(&format!("mods/{name}"), EntryKind::File)
                {
                    counts.mods += 1;
                    counts.mods_off += usize::from(!enabled);
                }
            }
        }
        if let Ok(saves) = self.source.folder("saves") {
            let names = saves
                .names(EntryKind::Directory)
                .map_err(|_| InstanceError::DirectoryUnavailable)?;
            counts.worlds = names
                .iter()
                .filter(|name| {
                    !choice.skip(&format!("saves/{name}"), EntryKind::Directory)
                        && saves
                            .folder(name)
                            .is_ok_and(|world| world.has_file("level.dat"))
                })
                .count();
        }
        Ok(counts)
    }

    pub(super) fn left_behind(&self) -> LeftBehind {
        self.left_behind
            .lock()
            .expect("left-behind list lock poisoned")
            .clone()
    }

    fn choice(&self) -> InstanceResult<Choice> {
        let mut taken = HashSet::new();
        let mut repeated = HashSet::new();
        if let Ok(mods) = self.source.folder("mods") {
            let mut names = mods
                .names(EntryKind::File)
                .map_err(|_| InstanceError::DirectoryUnavailable)?;
            names.sort_by_key(|name| !switched(name).1);
            for name in names {
                let Ok(portable) = PortableName::new(&name) else {
                    continue;
                };
                if !taken.insert(managed_content_name_key(&portable)) {
                    repeated.insert(portable.as_str().to_owned());
                }
            }
        }
        Ok(Choice {
            shared: self.shared.clone(),
            with_mods: self.with_mods,
            repeated,
            left_behind: LeftBehind::default(),
        })
    }
}

/// Every launcher here switches a file off by adding `.disabled`.
fn switched(name: &str) -> (&str, bool) {
    let split = name.len().saturating_sub(".disabled".len());
    match name.is_char_boundary(split).then(|| name.split_at(split)) {
        Some((enabled, suffix)) if suffix.eq_ignore_ascii_case(".disabled") => (enabled, false),
        _ => (name, true),
    }
}

fn copier<'a>(
    service: &'a InstanceService,
    cancel: &'a CancellationToken,
    sync: SyncMode<'a>,
    choice: &'a mut Choice,
) -> Copier<'a> {
    Copier {
        service,
        cancel,
        budget: CopyBudget {
            entries: MAX_ENTRIES,
            bytes: MAX_BYTES,
            file_bytes: MAX_FILE_BYTES,
        },
        sync,
        leave_out: Some(choice),
        copied: None,
        room: None,
    }
}

struct Choice {
    shared: Option<Shared>,
    with_mods: bool,
    repeated: HashSet<String>,
    left_behind: LeftBehind,
}

impl LeaveOut for Choice {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool {
        let (top, below) = match path.split_once('/') {
            Some((top, below)) => (top, Some(below)),
            None => (path, None),
        };
        let top = top.to_ascii_lowercase();
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.to_ascii_lowercase().starts_with(".axial")
            || name.eq_ignore_ascii_case(MANIFEST_FILE)
        {
            return true;
        }
        if kind == EntryKind::File && holds_sign_ins(name) {
            // The official launcher's own files lie beside the shared game folder.
            if below.is_some() || self.shared.is_none() {
                self.left_behind.sign_ins.add(path);
            }
            return true;
        }
        let Some(below) = below else {
            if TRANSIENT.contains(&top.as_str())
                || kind == EntryKind::File && (top.ends_with(".log") || top.starts_with("hs_err_"))
            {
                return true;
            }
            let belongs = self.belongs(&top);
            let unknown = [
                &SHARED_WITH_MODS[..],
                &SHARED_ONCE[..],
                &LAUNCHER_FOLDERS[..],
            ]
            .iter()
            .all(|known| !known.contains(&top.as_str()));
            if !belongs
                && unknown
                && kind == EntryKind::Directory
                && self.shared.as_ref().is_some_and(|shared| shared.rest)
            {
                self.left_behind.shared_folders.add(path);
            }
            return !belongs;
        };
        match top.as_str() {
            // The game holds this file open and writes it anew.
            "saves" if name == "session.lock" => true,
            "saves" => self.shared.as_ref().is_some_and(|shared| {
                let world = below.split('/').next().unwrap_or(below);
                !shared.worlds.iter().any(|mine| mine == world)
            }),
            "mods" if self.repeated.contains(below) => {
                self.left_behind.repeated_mods.add(path);
                true
            }
            _ => false,
        }
    }

    fn link(&mut self, path: &str) {
        self.left_behind.links.add(path);
    }

    fn unusable_name(&mut self, path: &str) {
        self.left_behind.unusable_names.add(path);
    }

    fn unreadable(&mut self, path: &str) {
        self.left_behind.unreadable = Some(path.to_owned());
    }
}

impl Choice {
    /// Whether this installation brings `top` along from a shared folder.
    fn belongs(&self, top: &str) -> bool {
        let Some(shared) = &self.shared else {
            return true;
        };
        SHARED_BY_ALL.contains(&top)
            || top == "saves"
            || self.with_mods && SHARED_WITH_MODS.contains(&top)
            || shared.rest && SHARED_ONCE.contains(&top)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(shared: Option<Shared>, with_mods: bool) -> Choice {
        Choice {
            shared,
            with_mods,
            repeated: HashSet::new(),
            left_behind: LeftBehind::default(),
        }
    }

    #[test]
    fn a_game_folder_comes_along_without_sign_ins_and_leftovers() {
        let mut choice = choice(None, true);
        for (path, kind) in [
            ("saves/Accounts", EntryKind::Directory),
            ("saves/World/level.dat", EntryKind::File),
            ("config/sodium-options.json", EntryKind::File),
            ("kubejs/startup.js", EntryKind::File),
            ("screenshots/logs", EntryKind::Directory),
        ] {
            assert!(!choice.skip(path, kind), "{path}");
        }
        for (path, kind) in [
            ("logs", EntryKind::Directory),
            ("Crash-Reports", EntryKind::Directory),
            ("latest.log", EntryKind::File),
            ("essential/microsoft_accounts.json", EntryKind::File),
            ("config/ias.json", EntryKind::File),
            ("axial.content.json", EntryKind::File),
            ("mods/.axial-lock.json", EntryKind::File),
            ("saves/World/session.lock", EntryKind::File),
        ] {
            assert!(choice.skip(path, kind), "{path}");
        }
        assert_eq!(
            choice.left_behind.sign_ins.first,
            ["essential/microsoft_accounts.json", "config/ias.json"]
        );
    }

    #[test]
    fn a_shared_folder_is_divided_between_installations() {
        let shared = |worlds: &[&str], rest| {
            Some(Shared {
                worlds: worlds.iter().map(|world| (*world).to_owned()).collect(),
                rest,
            })
        };
        let mut plain = choice(shared(&["Island"], false), false);
        let mut modded = choice(shared(&["Factory"], true), true);
        let folder = EntryKind::Directory;
        assert!(!plain.skip("saves/Island", folder) && modded.skip("saves/Island", folder));
        assert!(plain.skip("saves/Factory", folder) && !modded.skip("saves/Factory", folder));
        assert!(plain.skip("mods", folder) && !modded.skip("mods", folder));
        assert!(plain.skip("screenshots", folder) && !modded.skip("screenshots", folder));
        assert!(modded.skip("something-new", folder));
        assert_eq!(modded.left_behind.shared_folders.first, ["something-new"]);
        for choice in [&mut plain, &mut modded] {
            assert!(!choice.skip("options.txt", EntryKind::File));
            for own in ["versions", "assets", "libraries", "runtime"] {
                assert!(choice.skip(own, folder), "{own}");
            }
        }
    }
}
