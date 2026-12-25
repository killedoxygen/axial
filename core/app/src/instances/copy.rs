//! Copies a whole game folder into an instance that is not published yet: from
//! another launcher, or from an instance of Axial. Every file gets independent
//! bytes, also when the original has several names (hard links).

use super::{
    create::{INITIAL_DIRECTORIES, InstanceService, NativeEffect},
    model::{InstanceError, InstanceResult},
};
use crate::{
    files::{PortableName, ScopedDirectory, StageCreateOutcome, StagedFile},
    tasks::CancellationToken,
};
use axial_fs::{EntryKind, SyncMode};
use axial_minecraft::{download::has_install_space, portable_path::PortablePathKey};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_ENTRIES: usize = 1_000_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024 * 1024;

/// What the game, loaders, mods and the system make again.
const MADE_AGAIN: [&str; 15] = [
    "logs",
    "crash-reports",
    "downloads",
    "webcache",
    "webcache2",
    ".cache",
    "server-resource-packs",
    "usercache.json",
    "usernamecache.json",
    ".mixin.out",
    ".fabric",
    ".quilt",
    ".ds_store",
    "thumbs.db",
    "desktop.ini",
];

/// Whether a copy can do without this entry of a game folder.
pub(crate) fn made_again(path: &str, kind: EntryKind) -> bool {
    let path = path.to_ascii_lowercase();
    // The game holds the lock of a world open and writes it anew.
    MADE_AGAIN.contains(&path.as_str())
        || path.starts_with("saves/") && path.ends_with("/session.lock")
        || kind == EntryKind::File
            && !path.contains('/')
            && (path.ends_with(".log") || path.starts_with("hs_err_"))
}

/// Axial gives its unfinished files these names.
pub(crate) fn unfinished(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(".axial")
}

/// The space for a copy that needs `bytes` where files cannot be cloned.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub(crate) free: u64,
    pub(crate) bytes: u64,
}

/// Decides what a copy leaves behind, and hears about entries that an instance
/// cannot hold: refusing one stops the copy. Paths start at the copied folder.
pub(crate) trait LeaveOut {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool;
    fn link(&mut self, path: &str) -> InstanceResult<()>;
    fn unusable_name(&mut self, path: &str) -> InstanceResult<()>;
    /// The copy fails because of this file.
    fn unreadable(&mut self, _path: &str) {}
}

pub(crate) fn check_cancel(cancel: &CancellationToken) -> InstanceResult<()> {
    if cancel.is_cancelled() {
        Err(InstanceError::Cancelled)
    } else {
        Ok(())
    }
}

/// Copies files below an unpublished instance. The creation journal removes the
/// whole tree unless every copy succeeded. A copy keeps the date of its original
/// and shares its blocks where the file system can.
pub(crate) struct Copier<'a> {
    service: &'a InstanceService,
    cancel: &'a CancellationToken,
    entries: usize,
    bytes: u64,
    leave_out: &'a mut dyn LeaveOut,
    pub copied: Option<&'a AtomicU64>,
    pub room: Option<Room>,
}

impl<'a> Copier<'a> {
    pub(crate) fn new(
        service: &'a InstanceService,
        cancel: &'a CancellationToken,
        leave_out: &'a mut dyn LeaveOut,
    ) -> Self {
        Self {
            service,
            cancel,
            entries: MAX_ENTRIES,
            bytes: MAX_BYTES,
            leave_out,
            copied: None,
            room: None,
        }
    }

    /// Fills an instance. `flush` belongs after everything else it is given.
    pub(crate) fn game_folder(
        &mut self,
        source: &axial_fs::Directory,
        stage: &ScopedDirectory,
    ) -> InstanceResult<()> {
        self.walk(source, Some(stage), "", 0)?;
        for name in INITIAL_DIRECTORIES {
            let name = PortableName::new_exact(name).expect("fixed portable name");
            match stage.open_directory(&name) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.service.fresh_directory(stage, &name)?;
                }
                Err(_) => return Err(InstanceError::DirectoryUnavailable),
            }
        }
        Ok(())
    }

    /// Bytes that `game_folder` would copy, found by the same walk.
    pub(crate) fn measure(&mut self, source: &axial_fs::Directory) -> InstanceResult<u64> {
        let before = self.bytes;
        self.walk(source, None, "", 0)?;
        Ok(before - self.bytes)
    }

    fn walk(
        &mut self,
        source: &axial_fs::Directory,
        destination: Option<&ScopedDirectory>,
        path: &str,
        depth: usize,
    ) -> InstanceResult<()> {
        if depth > 64 {
            return Err(InstanceError::InvalidInput);
        }
        let limit = self.entries.clamp(1, axial_fs::MAX_DIRECTORY_LIST_ENTRIES);
        let (revision, listing) = source
            .revision()
            .and_then(|revision| Ok((revision, source.entries(limit)?)))
            .map_err(|_| self.unreadable(path))?;
        if listing.state() != axial_fs::DirectoryListingState::Complete {
            return Err(InstanceError::InvalidInput);
        }
        let mut portable = HashSet::new();
        for entry in listing.entries() {
            check_cancel(self.cancel)?;
            self.entries = self
                .entries
                .checked_sub(1)
                .ok_or(InstanceError::InvalidInput)?;
            let below = |name: &str| {
                if path.is_empty() {
                    name.to_owned()
                } else {
                    format!("{path}/{name}")
                }
            };
            let Some(name) = usable_name(entry, &mut portable) else {
                let path = below(&entry.name().to_string_lossy());
                self.leave_out.unusable_name(&path)?;
                continue;
            };
            let path = below(name.as_str());
            if self.leave_out.skip(&path, entry.kind()) {
                continue;
            }
            match entry.kind() {
                EntryKind::Directory => {
                    let child = source
                        .open_observed_directory(entry)
                        .map_err(|_| self.unreadable(&path))?;
                    let target = destination
                        .map(|parent| self.service.fresh_directory(parent, &name))
                        .transpose()?;
                    self.walk(&child, target.as_ref(), &path, depth + 1)?;
                }
                EntryKind::File => {
                    self.found_file(source, entry, destination, &name).map_err(
                        |error| match error {
                            InstanceError::DirectoryUnavailable => self.unreadable(&path),
                            error => error,
                        },
                    )?;
                }
                _ => self.leave_out.link(&path)?,
            }
        }
        source
            .validate_revision(&revision)
            .map_err(|_| InstanceError::Conflict)
    }

    fn unreadable(&mut self, path: &str) -> InstanceError {
        self.leave_out.unreadable(path);
        InstanceError::DirectoryUnavailable
    }

    fn found_file(
        &mut self,
        source: &axial_fs::Directory,
        entry: &axial_fs::DirectoryEntry,
        destination: Option<&ScopedDirectory>,
        name: &PortableName,
    ) -> InstanceResult<()> {
        let leaf =
            axial_fs::LeafName::new(entry.name()).map_err(|_| InstanceError::InvalidInput)?;
        let file = source
            .open_source(&leaf)
            .map_err(|_| InstanceError::DirectoryUnavailable)?;
        if let Some(destination) = destination {
            return self.write(&file, destination, name);
        }
        let size = file
            .revision()
            .map_err(|_| InstanceError::DirectoryUnavailable)?
            .size();
        self.bytes = self
            .bytes
            .checked_sub(size)
            .filter(|_| size <= MAX_FILE_BYTES)
            .ok_or(InstanceError::InvalidInput)?;
        Ok(())
    }

    pub(crate) fn write(
        &mut self,
        file: &axial_fs::SourceFile,
        destination: &ScopedDirectory,
        name: &PortableName,
    ) -> InstanceResult<()> {
        let service = self.service;
        let cancel = self.cancel;
        let revision = file
            .revision()
            .map_err(|_| InstanceError::DirectoryUnavailable)?;
        let limit = self.bytes.min(MAX_FILE_BYTES);
        if revision.size() > limit {
            return Err(InstanceError::DirectoryUnavailable);
        }
        let mut stage = created_stage(service, destination.stage_copy_in_build(name, file))?;
        let filled = if stage.is_clone() {
            if let Some(copied) = self.copied {
                copied.fetch_add(revision.size(), Ordering::Relaxed);
            }
            Ok(())
        } else {
            self.read_into(&mut stage, file, limit)
        };
        let kept = filled
            .and_then(|()| stage.keep_date(&revision))
            .and_then(|()| file.validate_revision(&revision));
        match kept {
            Ok(()) if !cancel.is_cancelled() => {}
            result => {
                let stopped = result.is_ok() || cancel.is_cancelled();
                return Err(discarded(service, stage).unwrap_or(if stopped {
                    InstanceError::Cancelled
                } else {
                    InstanceError::DirectoryUnavailable
                }));
            }
        };
        publish(service, stage, SyncMode::Never)?;
        self.bytes -= revision.size();
        Ok(())
    }

    fn read_into(
        &self,
        stage: &mut StagedFile,
        file: &axial_fs::SourceFile,
        limit: u64,
    ) -> std::io::Result<()> {
        if let Some(room) = self.room {
            let copied = self
                .copied
                .map_or(0, |copied| copied.load(Ordering::Relaxed));
            if !has_install_space(room.free, room.bytes.saturating_sub(copied)) {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
        }
        let mut reader = file.reader(limit)?;
        stage.copy_from(
            &mut CancellationReader {
                inner: &mut reader,
                cancel: self.cancel,
                copied: self.copied,
            },
            limit,
        )?;
        reader.finish()
    }
}

/// The one flush of a copy, before its record says that it is complete.
pub(crate) fn flush(stage: &ScopedDirectory) -> InstanceResult<()> {
    stage
        .capability()
        .sync()
        .map_err(|_| InstanceError::DirectoryUnavailable)
}

/// The portable spelling of a name that is still free in its directory.
fn usable_name(
    entry: &axial_fs::DirectoryEntry,
    taken: &mut HashSet<PortablePathKey>,
) -> Option<PortableName> {
    let name = PortableName::new(entry.utf8_name()?).ok()?;
    taken.insert(name.key()).then_some(name)
}

fn created_stage(
    service: &InstanceService,
    created: StageCreateOutcome,
) -> InstanceResult<StagedFile> {
    match created {
        StageCreateOutcome::Created(stage) => Ok(stage),
        StageCreateOutcome::NoEffect => Err(InstanceError::DirectoryUnavailable),
        unresolved => {
            service.retain(NativeEffect::StageCreate(unresolved));
            Err(InstanceError::SettlementRequired)
        }
    }
}

pub(crate) fn write_file(
    service: &InstanceService,
    destination: &ScopedDirectory,
    name: &PortableName,
    bytes: &[u8],
) -> InstanceResult<()> {
    let mut stage = created_stage(service, destination.stage_in_build(name))?;
    if stage.write_all(bytes).is_err() {
        let problem = discarded(service, stage);
        return Err(problem.unwrap_or(InstanceError::DirectoryUnavailable));
    }
    publish(service, stage, SyncMode::Full)
}

/// Removes an unfinished file, and says when that is not certain.
fn discarded(service: &InstanceService, stage: StagedFile) -> Option<InstanceError> {
    let (discard, pin) = stage.discard().into_parts();
    if matches!(discard, axial_fs::StageDiscardOutcome::Discarded) {
        return None;
    }
    service.retain(NativeEffect::StageDiscard(discard, pin));
    Some(InstanceError::SettlementRequired)
}

fn publish(service: &InstanceService, stage: StagedFile, sync: SyncMode<'_>) -> InstanceResult<()> {
    let sealed = match stage.seal(sync) {
        Ok(sealed) => sealed,
        Err(error) => {
            service.retain(NativeEffect::StageSeal(error));
            return Err(InstanceError::SettlementRequired);
        }
    };
    let (outcome, pin) = sealed.publish(sync).into_parts();
    match outcome {
        axial_fs::FilePromotionOutcome::Applied(_) => Ok(()),
        unresolved => {
            service.retain(NativeEffect::FilePublish(unresolved, pin));
            Err(InstanceError::SettlementRequired)
        }
    }
}

struct CancellationReader<'a, R> {
    inner: R,
    cancel: &'a CancellationToken,
    copied: Option<&'a AtomicU64>,
}
impl<R: std::io::Read> std::io::Read for CancellationReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let read = self.inner.read(bytes)?;
        if let Some(copied) = self.copied {
            copied.fetch_add(read as u64, Ordering::Relaxed);
        }
        Ok(read)
    }
}
