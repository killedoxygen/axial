//! Shared capability-to-capability payload copying for instance publication.
//! Callers choose the retained subtree policy; every file gets independent bytes,
//! also when the original has several names (hard links).

use super::{
    create::{InstanceService, NativeEffect},
    model::{InstanceError, InstanceResult},
};
use crate::{
    files::{PortableName, ScopedDirectory, StageCreateOutcome, StagedFile},
    tasks::CancellationToken,
};
use axial_minecraft::{download::has_install_space, portable_path::PortablePathKey};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) struct CopyBudget {
    pub(crate) entries: usize,
    pub(crate) bytes: u64,
    pub(crate) file_bytes: u64,
}

/// The space for a copy that needs `bytes` where files cannot be cloned.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub(crate) free: u64,
    pub(crate) bytes: u64,
}

/// Decides what a copy from another launcher's folder leaves behind, and hears
/// about entries that an instance cannot hold. Paths start at the copied folder.
pub(crate) trait LeaveOut {
    fn skip(&mut self, path: &str, kind: axial_fs::EntryKind) -> bool;
    fn link(&mut self, path: &str);
    fn unusable_name(&mut self, path: &str);
    /// The copy fails because of this file.
    fn unreadable(&mut self, path: &str);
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
    pub service: &'a InstanceService,
    pub cancel: &'a CancellationToken,
    pub budget: CopyBudget,
    /// Orders writes for one flush at the end instead of one for every file.
    pub sync: axial_fs::SyncMode<'a>,
    /// Without it, links and unusable names fail the copy.
    pub leave_out: Option<&'a mut dyn LeaveOut>,
    pub copied: Option<&'a AtomicU64>,
    pub room: Option<Room>,
}

impl Copier<'_> {
    pub(crate) fn tree(
        &mut self,
        source: &axial_fs::Directory,
        destination: &ScopedDirectory,
    ) -> InstanceResult<()> {
        self.tree_excluding(source, destination, |_| false)
    }

    /// Exclusions apply only to this directory, not to nested user directories.
    pub(crate) fn tree_excluding(
        &mut self,
        source: &axial_fs::Directory,
        destination: &ScopedDirectory,
        excluded: fn(&str) -> bool,
    ) -> InstanceResult<()> {
        self.walk(source, Some(destination), "", 0, excluded)
    }

    /// Bytes that `tree` would copy, found by the same walk.
    pub(crate) fn measure(
        &mut self,
        source: &axial_fs::Directory,
        path: &str,
    ) -> InstanceResult<u64> {
        let before = self.budget.bytes;
        self.walk(source, None, path, 0, |_| false)?;
        Ok(before - self.budget.bytes)
    }

    /// `path` names `source` when entries are left out and reported.
    pub(crate) fn walk(
        &mut self,
        source: &axial_fs::Directory,
        destination: Option<&ScopedDirectory>,
        path: &str,
        depth: usize,
        excluded: fn(&str) -> bool,
    ) -> InstanceResult<()> {
        if depth > 64 {
            return Err(InstanceError::InvalidInput);
        }
        let limit = self
            .budget
            .entries
            .clamp(1, axial_fs::MAX_DIRECTORY_LIST_ENTRIES);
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
            self.budget.entries = self
                .budget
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
            let name = match self.name(entry, &mut portable) {
                Some(name) => name,
                None => {
                    let left_out = self.leave_out.as_mut().ok_or(InstanceError::InvalidInput)?;
                    left_out.unusable_name(&below(&entry.name().to_string_lossy()));
                    continue;
                }
            };
            let path = below(name.as_str());
            if excluded(name.as_str())
                || self
                    .leave_out
                    .as_mut()
                    .is_some_and(|left_out| left_out.skip(&path, entry.kind()))
            {
                continue;
            }
            match entry.kind() {
                axial_fs::EntryKind::Directory => {
                    let child = source
                        .open_observed_directory(entry)
                        .map_err(|_| self.unreadable(&path))?;
                    let target = destination
                        .map(|parent| self.service.fresh_directory(parent, &name))
                        .transpose()?;
                    self.walk(&child, target.as_ref(), &path, depth + 1, |_| false)?;
                }
                axial_fs::EntryKind::File => {
                    self.found_file(source, entry, destination, &name).map_err(
                        |error| match error {
                            InstanceError::DirectoryUnavailable => self.unreadable(&path),
                            error => error,
                        },
                    )?;
                }
                _ => match self.leave_out.as_mut() {
                    Some(left_out) => left_out.link(&path),
                    None => return Err(InstanceError::DirectoryUnavailable),
                },
            }
        }
        source
            .validate_revision(&revision)
            .map_err(|_| InstanceError::Conflict)
    }

    fn unreadable(&mut self, path: &str) -> InstanceError {
        if let Some(left_out) = &mut self.leave_out {
            left_out.unreadable(path);
        }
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
        self.budget.bytes = self
            .budget
            .bytes
            .checked_sub(size)
            .filter(|_| size <= self.budget.file_bytes)
            .ok_or(InstanceError::InvalidInput)?;
        Ok(())
    }

    /// A name that is free in this directory. A foreign name only needs to have
    /// a portable spelling; one of Axial's own must already be it.
    fn name(
        &self,
        entry: &axial_fs::DirectoryEntry,
        taken: &mut HashSet<PortablePathKey>,
    ) -> Option<PortableName> {
        let spelling = entry.utf8_name()?;
        let name = if self.leave_out.is_some() {
            PortableName::new(spelling)
        } else {
            PortableName::new_exact(spelling)
        }
        .ok()?;
        taken.insert(name.key()).then_some(name)
    }

    pub(crate) fn file(
        &mut self,
        source: &axial_fs::Directory,
        destination: &ScopedDirectory,
        name: &PortableName,
        optional: bool,
    ) -> InstanceResult<()> {
        check_cancel(self.cancel)?;
        let leaf =
            axial_fs::LeafName::new(name.as_str()).map_err(|_| InstanceError::InvalidInput)?;
        match source.open_source(&leaf) {
            Ok(file) => self.write(&file, destination, name),
            Err(error) if optional && error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(InstanceError::DirectoryUnavailable),
        }
    }

    fn write(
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
        let limit = self.budget.bytes.min(self.budget.file_bytes);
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
                let (discard, pin) = stage.discard().into_parts();
                if !matches!(discard, axial_fs::StageDiscardOutcome::Discarded) {
                    service.retain(NativeEffect::StageDiscard(discard, pin));
                    return Err(InstanceError::SettlementRequired);
                }
                return Err(if result.is_ok() || cancel.is_cancelled() {
                    InstanceError::Cancelled
                } else {
                    InstanceError::DirectoryUnavailable
                });
            }
        };
        publish(service, stage, self.sync)?;
        self.budget.bytes -= revision.size();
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
        let (discard, pin) = stage.discard().into_parts();
        if !matches!(discard, axial_fs::StageDiscardOutcome::Discarded) {
            service.retain(NativeEffect::StageDiscard(discard, pin));
            return Err(InstanceError::SettlementRequired);
        }
        return Err(InstanceError::DirectoryUnavailable);
    }
    publish(service, stage, axial_fs::SyncMode::Full)
}

fn publish(
    service: &InstanceService,
    stage: StagedFile,
    sync: axial_fs::SyncMode<'_>,
) -> InstanceResult<()> {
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
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "instance copy cancelled",
            ));
        }
        let read = self.inner.read(bytes)?;
        if let Some(copied) = self.copied {
            copied.fetch_add(read as u64, Ordering::Relaxed);
        }
        Ok(read)
    }
}
