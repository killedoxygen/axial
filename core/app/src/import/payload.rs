//! What of a foreign game folder comes along, and its copy into a new instance.

use super::{
    Note, Shared,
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
        copy::{Copier, CopyBudget, LeaveOut, Room, check_cancel, write_file},
        create::{INITIAL_DIRECTORIES, InstanceService},
        model::{InstanceError, InstanceResult},
    },
    tasks::CancellationToken,
};
use axial_fs::{EntryKind, SyncMode};
use axial_minecraft::portable_path::{PortablePathKey, managed_content_name_key};
use std::{
    collections::HashSet,
    sync::{Arc, OnceLock, atomic::AtomicU64},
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

/// What comes along and what stays behind although the player may expect it.
#[derive(Debug, Default)]
pub(super) struct Survey {
    pub bytes: u64,
    /// Includes the ones that are switched off.
    pub mods: usize,
    pub mods_off: usize,
    pub worlds: usize,
    /// Mods and packs that may be published somewhere.
    content: Vec<(ContentKind, String)>,
    links: Listed,
    unusable_names: Listed,
    sign_ins: Listed,
    /// Folders beside the known ones in the official launcher's shared folder.
    shared_folders: Listed,
    /// Switched-off copies of a mod that is also there switched on.
    repeated_mods: usize,
}

impl Survey {
    pub(super) fn into_notes(self) -> impl Iterator<Item = Note> {
        let listed =
            |listed: Listed, note: fn(Listed) -> Note| (listed.count > 0).then(|| note(listed));
        [
            listed(self.links, Note::Links),
            listed(self.unusable_names, Note::UnusableNames),
            listed(self.sign_ins, Note::SignIns),
            listed(self.shared_folders, Note::SharedFolders),
            (self.repeated_mods > 0).then_some(Note::RepeatedMods(self.repeated_mods)),
        ]
        .into_iter()
        .flatten()
    }
}

/// Only the first paths are kept by name.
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

/// Everything a new instance is filled with. Nothing here can change the source.
#[derive(Clone)]
pub(crate) struct Payload {
    source: Outside,
    shared: Option<Shared>,
    with_mods: bool,
    manifest: Option<Arc<Vec<u8>>>,
    pub(super) copied: Arc<AtomicU64>,
    pub(super) room: Option<Room>,
    pub(super) unreadable: Arc<OnceLock<String>>,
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
            unreadable: Arc::default(),
        }
    }

    /// The walk of `fill` without writing anything.
    pub(super) fn survey(
        &self,
        service: &InstanceService,
        cancel: &CancellationToken,
    ) -> InstanceResult<Survey> {
        let mut choice = self.choice();
        let source = self.source.directory();
        let bytes = source
            .observe_validated(|| {
                copier(service, cancel, SyncMode::Full, &mut choice).measure(source)
            })
            .map_err(|_| InstanceError::Conflict)??;
        Ok(Survey {
            bytes,
            ..choice.survey
        })
    }

    pub(crate) fn fill(
        &self,
        service: &InstanceService,
        stage: &ScopedDirectory,
        cancel: &CancellationToken,
    ) -> InstanceResult<()> {
        let mut choice = self.choice();
        let mut copier = copier(
            service,
            cancel,
            SyncMode::Before(stage.capability()),
            &mut choice,
        );
        copier.copied = Some(&self.copied);
        copier.room = self.room;
        copier.tree(self.source.directory(), stage)?;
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

    /// Mods and packs of this instance, hashed for `recognise`. One that cannot
    /// be read or managed stays unknown.
    pub(super) fn content(
        &self,
        survey: &Survey,
        cancel: &CancellationToken,
    ) -> InstanceResult<Vec<LocalFile>> {
        let mut files = Vec::new();
        for (kind, path) in &survey.content {
            check_cancel(cancel)?;
            let (folder, name) = path.split_once('/').expect("content lies in a folder");
            let (filename, enabled) = switched(name);
            let read = self
                .source
                .folder(folder)
                .and_then(|folder| folder.file(name))
                .map(|file| LocalFile::read(*kind, filename.to_owned(), enabled, &file));
            files.extend(read.into_iter().flatten());
        }
        Ok(files)
    }

    /// Matches this instance's mods and packs with what Modrinth published.
    /// Returns how many mods it knows.
    pub(super) async fn recognise(
        &mut self,
        service: &ContentService,
        files: Vec<LocalFile>,
        cancel: &CancellationToken,
    ) -> Result<usize, MutationError> {
        let manifest = recognise(service, files, cancel).await?;
        if !manifest.is_empty() {
            self.manifest = Some(Arc::new(manifest.encode_managed()?));
        }
        let mods = manifest.entries().iter();
        Ok(mods
            .filter(|entry| entry.kind() == ContentKind::Mod)
            .count())
    }

    fn choice(&self) -> Choice {
        // The walk itself says when this folder cannot be read.
        let mods = self.source.folder("mods");
        let names = mods.and_then(|mods| mods.names(EntryKind::File));
        Choice {
            shared: self.shared.clone(),
            with_mods: self.with_mods,
            switched_on: names
                .unwrap_or_default()
                .iter()
                .filter(|name| switched(name).1)
                .filter_map(|name| key(name))
                .collect(),
            survey: Survey::default(),
            unreadable: self.unreadable.clone(),
        }
    }
}

/// The same for a mod that is switched on and one that is switched off.
fn key(name: &str) -> Option<PortablePathKey> {
    Some(managed_content_name_key(&PortableName::new(name).ok()?))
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
    switched_on: HashSet<PortablePathKey>,
    survey: Survey,
    unreadable: Arc<OnceLock<String>>,
}

impl LeaveOut for Choice {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool {
        let skipped = match path.split_once('/') {
            Some((top, below)) => self.skips_below(&top.to_ascii_lowercase(), below, path, kind),
            None => self.skips(path, kind),
        };
        if !skipped && kind == EntryKind::File {
            self.count(path);
        }
        skipped
    }

    fn link(&mut self, path: &str) {
        self.survey.links.add(path);
    }

    fn unusable_name(&mut self, path: &str) {
        self.survey.unusable_names.add(path);
    }

    fn unreadable(&mut self, path: &str) {
        let _ = self.unreadable.set(path.to_owned());
    }
}

impl Choice {
    fn skips(&mut self, name: &str, kind: EntryKind) -> bool {
        let top = name.to_ascii_lowercase();
        let top = top.as_str();
        let file = kind == EntryKind::File;
        if owned_by_axial(name)
            || TRANSIENT.contains(&top)
            || file && (top.ends_with(".log") || top.starts_with("hs_err_"))
        {
            return true;
        }
        let sign_ins = file && holds_sign_ins(name);
        let Some(shared) = &self.shared else {
            if sign_ins {
                self.survey.sign_ins.add(name);
            }
            return sign_ins;
        };
        // The official launcher's own files lie beside the shared game folder.
        let belongs = SHARED_BY_ALL.contains(&top)
            || top == "saves"
            || self.with_mods && SHARED_WITH_MODS.contains(&top)
            || shared.rest && SHARED_ONCE.contains(&top);
        if !belongs && !file && shared.rest {
            let known = [
                &SHARED_WITH_MODS[..],
                &SHARED_ONCE[..],
                &LAUNCHER_FOLDERS[..],
            ];
            if !known.iter().any(|known| known.contains(&top)) {
                self.survey.shared_folders.add(name);
            }
        }
        !belongs
    }

    fn skips_below(&mut self, top: &str, below: &str, path: &str, kind: EntryKind) -> bool {
        let name = below.rsplit('/').next().unwrap_or(below);
        if owned_by_axial(name) {
            return true;
        }
        if kind == EntryKind::File && holds_sign_ins(name) {
            self.survey.sign_ins.add(path);
            return true;
        }
        match top {
            // The game holds this file open and writes it anew.
            "saves" if name == "session.lock" => true,
            "saves" => self.shared.as_ref().is_some_and(|shared| {
                let world = below.split('/').next().unwrap_or(below);
                !shared.worlds.iter().any(|mine| mine == world)
            }),
            "mods" if kind == EntryKind::File && !switched(below).1 => {
                let repeated = key(below).is_some_and(|key| self.switched_on.contains(&key));
                self.survey.repeated_mods += usize::from(repeated);
                repeated
            }
            _ => false,
        }
    }

    fn count(&mut self, path: &str) {
        let [folder, name] = path.split('/').collect::<Vec<_>>()[..] else {
            let world = path.strip_prefix("saves/");
            let level = world.and_then(|world| world.strip_suffix("/level.dat"));
            self.survey.worlds += usize::from(level.is_some_and(|world| !world.contains('/')));
            return;
        };
        let (filename, enabled) = switched(name);
        let is = |extension: &str| {
            let actual = filename.rsplit_once('.').map(|(_, actual)| actual);
            actual.is_some_and(|actual| actual.eq_ignore_ascii_case(extension))
        };
        let kind = match folder {
            "mods" if is("jar") => {
                self.survey.mods += 1;
                self.survey.mods_off += usize::from(!enabled);
                ContentKind::Mod
            }
            "resourcepacks" if is("zip") => ContentKind::ResourcePack,
            "shaderpacks" if is("zip") => ContentKind::ShaderPack,
            _ => return,
        };
        self.survey.content.push((kind, path.to_owned()));
    }
}

/// Names that would mean something else in an instance of Axial.
fn owned_by_axial(name: &str) -> bool {
    name.eq_ignore_ascii_case(MANIFEST_FILE) || name.to_ascii_lowercase().starts_with(".axial")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(shared: Option<Shared>, with_mods: bool) -> Choice {
        Choice {
            shared,
            with_mods,
            switched_on: HashSet::new(),
            survey: Survey::default(),
            unreadable: Arc::default(),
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
            choice.survey.sign_ins.first,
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
        assert_eq!(modded.survey.shared_folders.first, ["something-new"]);
        for choice in [&mut plain, &mut modded] {
            assert!(!choice.skip("options.txt", EntryKind::File));
            for own in ["versions", "assets", "libraries", "runtime"] {
                assert!(choice.skip(own, folder), "{own}");
            }
        }
    }
}
