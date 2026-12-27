//! What of a foreign game folder comes along, and its copy into a new instance.

use super::{
    Note, Shared,
    downloads::from_curseforge,
    outside::{Outside, holds_sign_ins},
};
use crate::{
    content::{
        catalog::ContentService,
        install::MutationError,
        model::ContentKind,
        provenance::MANIFEST_FILE,
        recognise::{LocalFile, identities, recognise},
    },
    files::{PortableName, ScopedDirectory},
    guard::Guard,
    instances::{
        copy::{Copier, LeaveOut, Room, check_cancel, flush, made_again, unfinished, write_file},
        create::InstanceService,
        model::{InstanceError, InstanceResult},
    },
    launch::{mods::ModSet, tool::several},
    tasks::CancellationToken,
};
use axial_fs::{EntryKind, SourceFile};
use axial_minecraft::portable_path::{PortablePathKey, managed_content_name_key};
use sha1::{Digest, Sha1};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock, atomic::AtomicU64},
};

/// Meaningless outside the launcher that wrote it.
const OTHER_LAUNCHERS: &str = "
    debug natives bin instance.cfg instance.json instance.png manifest.json
    minecraftinstance.json profileimage .curseclient modrinth.index.json
    version.json folder.jpg .ftbapp modpack.json modpack.cfg hmclversion.cfg
    .hmcl pcl tlauncheradditional.json disabledmods";

/// Parts of a shared game folder that belong to every installation, that only
/// one with a loader uses, that come along once, and that are the launcher's.
const SHARED_BY_ALL: &str = "
    saves options.txt optionsof.txt optionsshaders.txt servers.dat hotbar.nbt
    command_history.txt resourcepacks shaderpacks";
const SHARED_WITH_MODS: &str = "mods config defaultconfigs kubejs";
const SHARED_ONCE: &str = "
    screenshots schematics datapacks journeymap xaero xaerowaypoints
    xaeroworldmap distant_horizons_server_data .bobby replay_recordings
    replay_videos emotes";
const LAUNCHER_FOLDERS: &str = "versions assets libraries runtime home instances";

fn among(names: &str, name: &str) -> bool {
    names.split_whitespace().any(|one| one == name)
}

/// ATLauncher moves everything that is switched off here.
const SWITCHED_OFF: &str = "disabledmods";

/// What comes along and what stays behind although the player may expect it.
#[derive(Debug, Default)]
pub(super) struct Survey {
    pub bytes: u64,
    /// Includes the ones that are switched off.
    pub mods: usize,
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
    pub(super) guard: Option<Guard>,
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
            guard: None,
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
        let mut bytes = source
            .observe_validated(|| Copier::new(service, cancel, &mut choice).measure(source))
            .map_err(|_| InstanceError::Conflict)??;
        for (_, name) in self.switched_off(&mut choice) {
            let file = self
                .kept_apart(name.as_str())
                .and_then(|file| file.revision());
            bytes += file.map_or(0, |revision| revision.size());
        }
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
        let switched_off = self.switched_off(&mut choice);
        let mut copier = Copier::new(service, cancel, &mut choice);
        copier.copied = Some(&self.copied);
        copier.room = self.room;
        copier.game_folder(self.source.directory(), stage)?;
        for (folder, name) in switched_off {
            let file = self.kept_apart(name.as_str());
            let folder = stage.open_directory(&folder);
            let (file, folder) = file.and_then(|file| Ok((file, folder?)))?;
            copier.write(&file, &folder, &name)?;
        }
        if let Some(manifest) = &self.manifest {
            let name = PortableName::new_exact(MANIFEST_FILE).expect("fixed portable name");
            write_file(service, stage, &name, manifest)?;
        }
        flush(stage)?;
        if let Err(error) = self.trust_downloads(stage) {
            tracing::warn!(kind = ?error.kind(), "The player may be asked about known mods");
        }
        Ok(())
    }

    /// Only the other launcher knows that a mod came from CurseForge. One that
    /// changed since is not that mod any more.
    fn trust_downloads(&self, game: &ScopedDirectory) -> std::io::Result<()> {
        let known = from_curseforge(&self.source);
        let Some(guard) = self.guard.as_ref().filter(|_| !known.is_empty()) else {
            return Ok(());
        };
        let mods = ModSet::observe(game)?;
        let folder = mods.directory()?;
        let files = several(mods.files().keys().collect(), |file| {
            let sha1 = Sha1::digest(std::fs::read(folder.join(file)).ok()?);
            known.contains(&hex::encode(sha1)).then_some(file)
        });
        guard.trust(&mods, files.into_iter().flatten());
        Ok(())
    }

    /// What ATLauncher keeps apart, with the folder and the name it gets here:
    /// `disabledmods/a.jar` becomes `mods/a.jar.disabled`.
    fn switched_off(&self, choice: &mut Choice) -> Vec<(PortableName, PortableName)> {
        let folder = self.source.folder(SWITCHED_OFF);
        let names = folder.and_then(|folder| folder.names(EntryKind::File));
        let names = names.unwrap_or_default();
        let new = names.iter().filter_map(|name| {
            let folder = if name.ends_with(".zip") {
                "resourcepacks"
            } else {
                "mods"
            };
            let new = format!("{name}.disabled");
            let portable = |name: &str| PortableName::new_exact(name).ok();
            let Some(place) = portable(folder).zip(portable(&new)) else {
                let path = format!("{SWITCHED_OFF}/{name}");
                choice.survey.unusable_names.add(&path);
                return None;
            };
            let skipped = choice.skip(&format!("{folder}/{new}"), EntryKind::File);
            (!skipped).then_some(place)
        });
        new.collect()
    }

    fn kept_apart(&self, name: &str) -> std::io::Result<SourceFile> {
        let folder = self.source.folder(SWITCHED_OFF)?;
        folder.file(switched(name).0)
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
            let folder = self.source.folder(folder);
            let file = folder
                .and_then(|folder| folder.file(name))
                .or_else(|_| self.kept_apart(filename));
            let read = file.map(|file| LocalFile::read(*kind, filename.to_owned(), enabled, &file));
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
        let identities = identities(service, files.iter().map(LocalFile::sha512), cancel).await?;
        let manifest = recognise(service, files, &identities, cancel).await?;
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
            folder: self.source.folder_name().to_ascii_lowercase(),
            shared: self.shared.clone(),
            with_mods: self.with_mods,
            switched_on: names
                .unwrap_or_default()
                .iter()
                .filter(|name| switched(name).1)
                .filter_map(|name| key(name))
                .collect(),
            linked: SHARED_BY_ALL
                .split_whitespace()
                .filter_map(|name| Some((name, self.source.linked(name).ok()?)))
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

struct Choice {
    folder: String,
    shared: Option<Shared>,
    with_mods: bool,
    switched_on: HashSet<PortablePathKey>,
    /// The Modrinth App keeps the server list and other files of the game in one
    /// place for all instances.
    linked: HashMap<&'static str, SourceFile>,
    survey: Survey,
    unreadable: Arc<OnceLock<String>>,
}

impl LeaveOut for Choice {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool {
        let skipped = made_again(path, kind)
            || match path.split_once('/') {
                Some((top, below)) => {
                    self.skips_below(&top.to_ascii_lowercase(), below, path, kind)
                }
                None => self.skips(path, kind),
            };
        if !skipped && kind == EntryKind::File {
            self.count(path);
        }
        skipped
    }

    fn link(&mut self, path: &str) -> InstanceResult<Option<SourceFile>> {
        let file = self.linked.remove(path);
        if file.is_none() {
            self.survey.links.add(path);
        }
        Ok(file)
    }

    fn unusable_name(&mut self, path: &str) -> InstanceResult<()> {
        self.survey.unusable_names.add(path);
        Ok(())
    }

    fn unreadable(&mut self, path: &str) {
        let _ = self.unreadable.set(path.to_owned());
    }
}

impl Choice {
    fn skips(&mut self, name: &str, kind: EntryKind) -> bool {
        let top = name.to_ascii_lowercase();
        let file = kind == EntryKind::File;
        // A version that is its own game folder holds the game itself as well.
        let game = [".json", ".jar"].map(|end| top.strip_suffix(end));
        if owned_by_axial(name)
            || among(OTHER_LAUNCHERS, &top)
            || top.starts_with("natives-")
            || top.ends_with("-natives")
            || file && game.contains(&Some(&self.folder))
        {
            return true;
        }
        if file && holds_sign_ins(name) {
            if self.shared.is_none() {
                self.survey.sign_ins.add(name);
            }
            return true;
        }
        let Some(shared) = &self.shared else {
            return false;
        };
        // The launcher's own files lie beside the shared game folder.
        let belongs = among(SHARED_BY_ALL, &top)
            || self.with_mods && among(SHARED_WITH_MODS, &top)
            || shared.rest && among(SHARED_ONCE, &top);
        let mut known = [SHARED_WITH_MODS, LAUNCHER_FOLDERS].into_iter();
        if !belongs && !file && shared.rest && !known.any(|names| among(names, &top)) {
            self.survey.shared_folders.add(name);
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
        let (filename, _) = switched(name);
        let is = |extension: &str| {
            let actual = filename.rsplit_once('.').map(|(_, actual)| actual);
            actual.is_some_and(|actual| actual.eq_ignore_ascii_case(extension))
        };
        let kind = match folder {
            "mods" if is("jar") => {
                self.survey.mods += 1;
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
    name.eq_ignore_ascii_case(MANIFEST_FILE) || unfinished(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(shared: Option<Shared>, with_mods: bool) -> Choice {
        Choice {
            folder: "1.20.1".into(),
            shared,
            with_mods,
            switched_on: HashSet::new(),
            linked: HashMap::new(),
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
            ("1.20.1.jar", EntryKind::File),
            ("natives-windows", EntryKind::Directory),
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
