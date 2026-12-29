//! Copies folders of the player: a whole game folder into a new instance, from another
//! launcher or from an instance of Axial, and a world into its backup. The new folder has
//! no name yet, so whoever asked removes it when a copy fails.

use super::model::{InstanceError, InstanceResult};
use crate::tasks::CancellationToken;
use axial_fs::{EntryKind, Stamp};
use axial_minecraft::files::has_install_space;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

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

/// The path of an entry in a folder of the copy.
pub(crate) fn below(folder: &str, name: &OsStr) -> String {
    match folder {
        "" => name.to_string_lossy().into_owned(),
        folder => format!("{folder}/{}", name.to_string_lossy()),
    }
}

/// The space for a copy that needs `bytes` where files cannot be cloned.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub(crate) free: u64,
    pub(crate) bytes: u64,
}

/// Decides what a copy leaves behind. Paths start at the copied folder.
pub(crate) trait LeaveOut {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool;
    /// The file to copy in place of a link, if one comes along.
    fn link(&mut self, path: &str) -> InstanceResult<Option<PathBuf>>;
    /// What an entry of this folder is called in the copy. Without a name it stays behind.
    fn name(&mut self, _folder: &str, name: &OsStr) -> Option<OsString> {
        Some(name.to_owned())
    }
    /// The copy fails because of this file.
    fn unreadable(&mut self, _path: &str) {}
}

/// Takes everything along but what this names. A link stops the copy, so nothing is
/// missing unnoticed.
pub(crate) struct Everything(pub fn(&str, EntryKind) -> bool);

impl LeaveOut for Everything {
    fn skip(&mut self, path: &str, kind: EntryKind) -> bool {
        self.0(path, kind)
    }

    fn link(&mut self, path: &str) -> InstanceResult<Option<PathBuf>> {
        Err(InstanceError::NotCopyable(path.to_owned()))
    }
}

pub(crate) fn check_cancel(cancel: &CancellationToken) -> InstanceResult<()> {
    if cancel.is_cancelled() {
        Err(InstanceError::Cancelled)
    } else {
        Ok(())
    }
}

/// A copy keeps the date of its original and shares its blocks where the disk can. It
/// gets independent bytes, also when the original has several names (hard links).
pub(crate) struct Copier<'a> {
    cancel: &'a CancellationToken,
    leave_out: &'a mut dyn LeaveOut,
    pub copied: Option<&'a AtomicU64>,
    pub room: Option<Room>,
}

impl<'a> Copier<'a> {
    pub(crate) fn new(cancel: &'a CancellationToken, leave_out: &'a mut dyn LeaveOut) -> Self {
        Self {
            cancel,
            leave_out,
            copied: None,
            room: None,
        }
    }

    /// Copies what is in a folder into another one.
    pub(crate) fn folder(&mut self, source: &Path, target: &Path) -> InstanceResult<()> {
        self.walk(source, Some(target), "", 0).map(|_| ())
    }

    /// Bytes that `folder` would copy, found by the same walk.
    pub(crate) fn measure(&mut self, source: &Path) -> InstanceResult<u64> {
        self.walk(source, None, "", 0)
    }

    fn walk(
        &mut self,
        source: &Path,
        target: Option<&Path>,
        path: &str,
        depth: usize,
    ) -> InstanceResult<u64> {
        if depth > 64 {
            return Err(InstanceError::InvalidInput);
        }
        let (before, entries) = Stamp::of_folder(source)
            .and_then(|before| Ok((before, axial_fs::list(source)?)))
            .map_err(|error| self.unreadable(path, error.into()))?;
        let mut bytes = 0;
        for (name, kind) in entries {
            check_cancel(self.cancel)?;
            let Some(new) = self.leave_out.name(path, &name) else {
                continue;
            };
            let path = below(path, &new);
            if self.leave_out.skip(&path, kind) {
                continue;
            }
            let source = source.join(name);
            let target = target.map(|folder| folder.join(new));
            let file = match kind {
                EntryKind::Directory => {
                    target.as_ref().map(fs::create_dir).transpose()?;
                    bytes += self.walk(&source, target.as_deref(), &path, depth + 1)?;
                    None
                }
                EntryKind::File => Some(source),
                _ => self.leave_out.link(&path)?,
            };
            let Some(file) = file else { continue };
            let size = match &target {
                Some(target) => self.file(&file, target),
                None => Stamp::of_file(&file)
                    .map(|file| file.size())
                    .map_err(InstanceError::from),
            };
            bytes += size.map_err(|error| self.unreadable(&path, error))?;
        }
        if Stamp::of_folder(source).ok() != Some(before) {
            return Err(InstanceError::Conflict);
        }
        Ok(bytes)
    }

    fn unreadable(&mut self, path: &str, error: InstanceError) -> InstanceError {
        if matches!(error, InstanceError::Files(_)) {
            self.leave_out.unreadable(path);
        }
        error
    }

    /// Copies one file and says how large it is.
    pub(crate) fn file(&mut self, source: &Path, target: &Path) -> InstanceResult<u64> {
        let before = Stamp::of_file(source)?;
        let mut original = axial_fs::open(source)?;
        let (mut copy, is_whole) = axial_fs::create_clone(&original, target)?;
        if is_whole {
            self.count(before.size());
        } else {
            self.read_into(&mut copy, &mut original)?;
        }
        if let Ok(date) = original.metadata()?.modified() {
            // Not every disk can keep every date.
            let _ = copy.set_modified(date);
        }
        axial_fs::hand_over(&copy)?;
        if Stamp::of_file(source).ok() != Some(before) {
            return Err(InstanceError::Conflict);
        }
        Ok(before.size())
    }

    fn read_into(&self, copy: &mut fs::File, original: &mut fs::File) -> InstanceResult<()> {
        if let Some(room) = self.room {
            let copied = self
                .copied
                .map_or(0, |copied| copied.load(Ordering::Relaxed));
            if !has_install_space(room.free, room.bytes.saturating_sub(copied)) {
                return Err(io::Error::from(io::ErrorKind::StorageFull).into());
            }
        }
        let mut buffer = vec![0; 256 << 10];
        loop {
            check_cancel(self.cancel)?;
            match original.read(&mut buffer)? {
                0 => return Ok(()),
                read => {
                    copy.write_all(&buffer[..read])?;
                    self.count(read as u64);
                }
            }
        }
    }

    fn count(&self, bytes: u64) {
        if let Some(copied) = self.copied {
            copied.fetch_add(bytes, Ordering::Relaxed);
        }
    }
}
