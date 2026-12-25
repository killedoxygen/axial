//! The journal of every change to a player's mods, packs and shaders.
//!
//! The database holds what a change means before its first file moves. New files wait in
//! a private folder inside the game folder until all of them are there. Then each old
//! file moves into that folder, each new one to its place, and the list of managed
//! content last. After an exit the next start sees from the folder whether the change is
//! complete, and otherwise undoes it. The folder goes after the record. Without a record
//! it still tells whether it holds files of the player that nothing has replaced.

use super::{
    install::{
        JarScreen, MAX_CONTENT_FILE_BYTES, MutationError, Proof, alternate_path, is_direct_content,
        observe_path, read_path,
    },
    packs::{Overrides, PackPlan},
    provenance::MANIFEST_FILE,
};
use crate::{
    files::ScopedDirectory,
    instances::{directory::RegisteredInstance, model::InstanceId},
    tasks::CancellationToken,
};
use axial_fs::{FileTrouble, inside, move_new, remove_tree};
use axial_minecraft::{
    DownloadProgress,
    download::has_install_space,
    fetch::{self, FetchError, Hash, Want},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

const FOLDER: &str = ".axial-content-";
/// Files still arrive here.
const LOADING: &str = "loading";
/// The same folder once all of them are there, so before the first file moves.
const NEW: &str = "new";
const OLD: &str = "old";
/// The new list of managed content, beside the new files. It moves last.
const LIST: &str = "list";
const PARALLEL_DOWNLOADS: usize = 64;

/// What a change means, as the database keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Receipt {
    pub(super) operation_id: uuid::Uuid,
    pub(super) instance_id: InstanceId,
    pub(super) changes: Vec<Change>,
    #[serde(skip)]
    pub(super) before_manifest: Option<Vec<u8>>,
    #[serde(skip)]
    after_manifest: Vec<u8>,
    /// Other files that the plan relies on, as they were found.
    #[serde(skip)]
    relies_on: Vec<(String, Option<Proof>)>,
}

impl Receipt {
    pub(super) fn new(
        instance: &RegisteredInstance,
        before_manifest: Option<Vec<u8>>,
        after_manifest: Vec<u8>,
        changes: Vec<Change>,
        relies_on: Vec<(String, Option<Proof>)>,
    ) -> Self {
        Self {
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            changes,
            before_manifest,
            after_manifest,
            relies_on,
        }
    }

    pub(super) fn after_manifest(&self) -> &[u8] {
        &self.after_manifest
    }

    #[cfg(test)]
    pub(super) fn set_after(&mut self, manifest: Vec<u8>) {
        self.after_manifest = manifest;
    }

    #[cfg(test)]
    pub(super) fn with_fixture(mut self, fixture: Option<&(String, String)>) -> Self {
        for change in &mut self.changes {
            if let (Some(Source::Download(url)), Some((recorded, local))) =
                (&mut change.source, fixture)
                && url == recorded
            {
                *url = local.clone();
            }
        }
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Change {
    pub(super) path: String,
    pub(super) before: Option<Proof>,
    pub(super) after: Option<Proof>,
    #[serde(skip)]
    pub(super) source: Option<Source>,
}

/// Where a new file comes from, unless the caller hands over its bytes.
#[derive(Clone, Debug)]
pub(super) enum Source {
    Download(String),
    /// Another file of the instance.
    Local(String),
    Override,
}

pub(super) struct Work<'a> {
    pub(super) instance: &'a RegisteredInstance,
    pub(super) receipt: &'a Receipt,
    pub(super) payloads: HashMap<String, Vec<u8>>,
    pub(super) pack: Option<&'a PackPlan>,
    pub(super) screen: Option<&'a JarScreen>,
    pub(super) report: Report,
    pub(super) cancel: &'a CancellationToken,
}

pub(super) type Report = Arc<dyn Fn(DownloadProgress) + Send + Sync>;

impl From<io::Error> for MutationError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::AlreadyExists => Self::Conflict,
            _ => Self::Files(error.into()),
        }
    }
}

impl From<FetchError> for MutationError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::File(error) => error.into(),
            FetchError::WrongHash | FetchError::WrongSize { .. } | FetchError::TooLarge { .. } => {
                Self::Integrity
            }
            _ => Self::Download,
        }
    }
}

/// Makes the change or leaves everything as it was. Only `Pending` leaves work for the
/// next start.
pub(super) async fn apply(work: Work<'_>) -> Result<(), MutationError> {
    let (instance, receipt) = (work.instance.clone(), work.receipt.clone());
    let game = instance.game_directory().read_projection()?;
    let folder = private_folder(&game, &receipt);
    let ready = prepare(work, &game, &folder).await;
    blocking(move || {
        let swapped = ready.and_then(|()| {
            preflight(instance.game_directory(), &receipt)?;
            swap(&game, &folder, &receipt)
        });
        if swapped.is_err() {
            undo(&game, &folder, &receipt).map_err(|_| MutationError::Pending)?;
        }
        // The record goes next, so nothing of the change may still wait for the disk.
        axial_fs::flush(&game).map_err(|_| MutationError::Pending)?;
        swapped
    })
    .await
}

/// Ends a change that an exit interrupted, and tells whether it is complete.
pub(super) fn settle(
    instance: &RegisteredInstance,
    receipt: &Receipt,
) -> Result<bool, MutationError> {
    let game = instance.game_directory().read_projection()?;
    let folder = private_folder(&game, receipt);
    let complete = is_complete(&folder)?;
    if !complete {
        undo(&game, &folder, receipt)?;
    }
    axial_fs::flush(&game)?;
    Ok(complete)
}

/// Removes what a change that has ended leaves, once its record is gone.
pub(super) async fn forget(instance: &RegisteredInstance, receipt: &Receipt) {
    if let Ok(game) = instance.game_directory().read_projection() {
        let folder = private_folder(&game, receipt);
        let _ = tokio::task::spawn_blocking(move || discard(&folder)).await;
    }
}

/// Clears what changes without a record left. If one of them is not complete, its folder
/// holds the only copy of the player's old files, so they go back first.
pub(crate) fn clear(game: &Path) -> io::Result<()> {
    for entry in fs::read_dir(game)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(FOLDER) {
            let folder = entry.path();
            if !is_complete(&folder)? {
                put_back(&folder.join(OLD), game)?;
            }
            discard(&folder);
        }
    }
    Ok(())
}

fn is_complete(folder: &Path) -> io::Result<bool> {
    let new = folder.join(NEW);
    Ok(new.try_exists()? && !new.join(LIST).try_exists()?)
}

/// What cannot be removed now goes with the next change. The old files go first, because
/// without the others a complete change looks like an unfinished one.
fn discard(folder: &Path) {
    let _ = remove_tree(&folder.join(OLD)).and_then(|()| remove_tree(folder));
}

fn private_folder(game: &Path, receipt: &Receipt) -> PathBuf {
    game.join(format!("{FOLDER}{}", receipt.operation_id.simple()))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, MutationError> + Send + 'static,
) -> Result<T, MutationError> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|_| MutationError::Pending)?
}

/// Brings every new file into the private folder and checks it.
async fn prepare(mut work: Work<'_>, game: &Path, folder: &Path) -> Result<(), MutationError> {
    let changes = &work.receipt.changes;
    let sizes = || {
        changes
            .iter()
            .filter_map(|change| Some(change.after.as_ref()?.size))
    };
    let progress = Arc::new(Progress {
        report: work.report,
        files: sizes().count() as i32,
        bytes: sizes().sum(),
        done: Mutex::default(),
    });
    let free = work
        .instance
        .game_directory()
        .capability()
        .available_bytes();
    if progress.bytes > 0 && free.is_some_and(|free| !has_install_space(free, progress.bytes)) {
        return Err(MutationError::Files(FileTrouble::DiskFull));
    }
    let loading = folder.join(LOADING);
    let mut near = Vec::new();
    let mut downloads = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        let Some(after) = &change.after else { continue };
        let part = loading.join(index.to_string());
        let from = match (work.payloads.remove(&change.path), &change.source) {
            (Some(bytes), _) => Near::Bytes(bytes),
            (None, Some(Source::Local(path))) => Near::Copy(inside(game, path)?),
            (None, Some(Source::Override)) => Near::Override(change.path.clone()),
            (None, Some(Source::Download(url))) => {
                let want = Want::new(url, MAX_CONTENT_FILE_BYTES)
                    .size(Some(after.size))
                    .hash(Hash::from_hex(&after.sha512));
                downloads.push((want, part));
                continue;
            }
            (None, None) => return Err(MutationError::Changed),
        };
        near.push((from, part, after.clone()));
    }
    let overrides = work.pack.map(PackPlan::open_overrides).transpose()?;
    let game = game.to_owned();
    let arriving = loading.clone();
    let (cancel, counted) = (work.cancel.clone(), progress.clone());
    blocking(move || {
        // Nobody else changes this instance now, so other private folders are left over.
        clear(&game)?;
        fs::create_dir_all(&arriving)?;
        if counted.files > 0 {
            counted.add(0, 0);
        }
        bring(near, overrides, &counted, &cancel)
    })
    .await?;
    let download = |(want, part): (Want, PathBuf)| {
        let progress = progress.clone();
        async move {
            fetch::download(&want, &part, |bytes| progress.add(0, bytes)).await?;
            progress.add(1, 0);
            Ok::<_, MutationError>(())
        }
    };
    let downloads: Vec<_> = downloads.into_iter().map(download).collect();
    let downloads = stream::iter(downloads)
        .buffer_unordered(PARALLEL_DOWNLOADS)
        .try_collect::<()>();
    let downloaded = work.cancel.run(downloads).await;
    downloaded.ok_or(MutationError::Cancelled)??;
    if let Some(screen) = work.screen {
        let refused = screen.refused(work.receipt, &loading);
        if !refused.is_empty() {
            return Err(MutationError::Incompatible(refused));
        }
    }
    tell(&progress.report, "content_commit", 0, 1, None);
    if work.cancel.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    Ok(())
}

/// A new file that is on this computer already.
enum Near {
    Bytes(Vec<u8>),
    Copy(PathBuf),
    Override(String),
}

fn bring(
    files: Vec<(Near, PathBuf, Proof)>,
    mut overrides: Option<Overrides>,
    progress: &Progress,
    cancel: &CancellationToken,
) -> Result<(), MutationError> {
    for (from, part, expected) in files {
        if cancel.is_cancelled() {
            return Err(MutationError::Cancelled);
        }
        let bytes = match from {
            Near::Bytes(bytes) => bytes,
            Near::Copy(path) => fs::read(path)?,
            Near::Override(path) => {
                let overrides = overrides.as_mut().ok_or(MutationError::Changed)?;
                overrides.read(&path)?
            }
        };
        if Proof::bytes(&bytes) != expected {
            return Err(MutationError::Integrity);
        }
        axial_fs::create(&part, &bytes)?;
        progress.add(1, bytes.len() as i64);
    }
    Ok(())
}

/// The player may have changed something while files arrived.
pub(super) fn preflight(game: &ScopedDirectory, receipt: &Receipt) -> Result<(), MutationError> {
    if read_path(game, MANIFEST_FILE)? != receipt.before_manifest {
        return Err(MutationError::Changed);
    }
    let changed: HashSet<&str> = receipt.changes.iter().map(|c| c.path.as_str()).collect();
    // Of a file and its disabled copy only one may exist.
    let twins = receipt.changes.iter().map(|change| &change.path);
    let twins = twins
        .filter(|path| is_direct_content(path))
        .map(|path| alternate_path(path))
        .filter(|path| !changed.contains(path.as_str()))
        .map(|path| (path, None));
    let changes = receipt.changes.iter();
    let changes = changes.map(|change| (change.path.clone(), change.before.clone()));
    for (path, expected) in changes
        .chain(twins)
        .chain(receipt.relies_on.iter().cloned())
    {
        if observe_path(game, &path)? != expected {
            return Err(MutationError::Conflict);
        }
    }
    Ok(())
}

fn swap(game: &Path, folder: &Path, receipt: &Receipt) -> Result<(), MutationError> {
    let (loading, new) = (folder.join(LOADING), folder.join(NEW));
    axial_fs::create(&loading.join(LIST), &receipt.after_manifest)?;
    move_new(&loading, &new)?;
    axial_fs::flush(folder)?;
    let changes = || receipt.changes.iter().enumerate();
    for (_, change) in changes().filter(|(_, change)| change.before.is_some()) {
        let old = inside(&folder.join(OLD), &change.path)?;
        fs::create_dir_all(old.parent().unwrap_or(folder))?;
        move_new(&inside(game, &change.path)?, &old)?;
        moved();
    }
    for (index, change) in changes().filter(|(_, change)| change.after.is_some()) {
        let place = inside(game, &change.path)?;
        fs::create_dir_all(place.parent().unwrap_or(game))?;
        move_new(&new.join(index.to_string()), &place)?;
        moved();
    }
    axial_fs::replace(&new.join(LIST), &game.join(MANIFEST_FILE))?;
    moved();
    Ok(())
}

/// Can be repeated when an exit interrupts it. A file that the change does not know is
/// the player's. It stays, and the old file gets a name beside it.
fn undo(game: &Path, folder: &Path, receipt: &Receipt) -> Result<(), MutationError> {
    let new = folder.join(NEW);
    // Files only move once the folder has its final name.
    if new.try_exists()? {
        for (index, change) in receipt.changes.iter().enumerate() {
            let (place, new) = (inside(game, &change.path)?, new.join(index.to_string()));
            if let Some(after) = &change.after
                && !new.exists()
                && place.is_file()
                && Proof::bytes(&fs::read(&place)?) == *after
            {
                move_new(&place, &new)?;
            }
        }
    }
    Ok(put_back(&folder.join(OLD), game)?)
}

fn put_back(from: &Path, to: &Path) -> io::Result<()> {
    let files = match fs::read_dir(from) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    for file in files {
        let file = file?;
        let (old, place) = (file.path(), to.join(file.file_name()));
        if file.file_type()?.is_dir() {
            put_back(&old, &place)?;
        } else {
            fs::create_dir_all(to)?;
            restore(&old, &place)?;
        }
    }
    Ok(())
}

fn restore(old: &Path, place: &Path) -> io::Result<()> {
    let mut to = place.to_owned();
    for number in 1.. {
        match move_new(old, &to) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let mut name = place.as_os_str().to_owned();
                name.push(".old");
                if number > 1 {
                    name.push(number.to_string());
                }
                to = name.into();
            }
            restored => return restored,
        }
    }
    unreachable!("some name is free")
}

struct Progress {
    report: Report,
    files: i32,
    bytes: u64,
    /// Files and bytes that arrived, and the last percentage told.
    done: Mutex<(i32, i64, i64)>,
}

impl Progress {
    /// Tells about each file and each percent.
    fn add(&self, files: i32, bytes: i64) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        done.0 += files;
        done.1 += bytes;
        let percent = done.1 * 100 / self.bytes.max(1) as i64;
        if bytes == 0 || files > 0 || percent != done.2 {
            done.2 = percent;
            let bytes = Some((done.1 as u64, self.bytes));
            tell(&self.report, "content_download", done.0, self.files, bytes);
        }
    }
}

pub(super) fn tell_complete(report: &Report) {
    tell(report, "content_commit", 1, 1, None);
}

fn tell(report: &Report, phase: &str, current: i32, total: i32, bytes: Option<(u64, u64)>) {
    report(DownloadProgress {
        phase: phase.into(),
        current,
        total,
        file: None,
        error: None,
        done: false,
        bytes_done: bytes.map(|(done, _)| done),
        bytes_total: bytes.map(|(_, total)| total),
    });
}

#[cfg(any(test, feature = "test-support"))]
static MOVES_LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Ends the process with 42 after so many moves of the next change.
#[cfg(any(test, feature = "test-support"))]
pub fn exit_after_moves_for_test(moves: usize) {
    MOVES_LEFT.store(moves, std::sync::atomic::Ordering::Relaxed);
}

fn moved() {
    #[cfg(any(test, feature = "test-support"))]
    match MOVES_LEFT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => {}
        1 => std::process::exit(42),
        left => exit_after_moves_for_test(left - 1),
    }
}
