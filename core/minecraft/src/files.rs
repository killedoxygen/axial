//! The files of the game. A file is right when its hash is. What is right stays, the rest is
//! downloaded beside the library and moved to its place. So an interrupted installation needs
//! no repair: the next one finds what is there and goes on.

use crate::download::DownloadError;
use crate::fetch::{self, Hash, Want};
use crate::launch::bundled_library;
use axial_fs::{FileTrouble, Stamp};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkError, PhysicalWorkParallelism, PhysicalWorkRequest,
    process_physical_work,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::OwnedMutexGuard;

/// No file of any version is larger, and no version has more or larger files together.
pub const MAX_FILE: u64 = 512 << 20;
pub const MAX_FILES: usize = 200_000;
pub const MAX_TOTAL: u64 = 16 << 30;
/// Up to this size a file is downloaded in memory and written at once.
const SMALL: u64 = 1 << 20;
const PARALLEL: usize = 64;
/// What stays free for everything else that writes to the disk.
pub const HEADROOM: u64 = 128 << 20;

pub fn has_install_space(free: u64, bytes: u64) -> bool {
    free.checked_sub(bytes).is_some_and(|left| left >= HEADROOM)
}

/// An unknown amount is not a full disk.
pub fn require_space(folder: &Path, bytes: u64) -> io::Result<()> {
    match axial_fs::free_space(folder) {
        Some(free) if !has_install_space(free, bytes) => Err(io::ErrorKind::StorageFull.into()),
        _ => Ok(()),
    }
}

/// A file that a version needs, and where it comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    /// Below the folder, with `/` between the names.
    pub path: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub is_program: bool,
    pub packed: Option<Packed>,
}

/// The same file, compressed with LZMA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packed {
    pub url: String,
    pub sha1: String,
    pub size: u64,
}

impl Wanted {
    /// Two versions share the parts of a file they both want.
    fn part_name(&self) -> String {
        let content = self.sha1.as_deref().unwrap_or(&self.url);
        hex::encode(Sha1::digest(format!("{}\n{content}", self.path)))
    }

    fn hash(&self) -> Result<Option<Hash>, DownloadError> {
        let parse = |sha1: &String| match Hash::from_hex(sha1) {
            Some(hash @ Hash::Sha1(_)) => Ok(hash),
            _ => Err(DownloadError::metadata("a file has an invalid checksum")),
        };
        self.sha1.as_ref().map(parse).transpose()
    }
}

/// A file in its place, as it was when its content was right.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameFile {
    pub path: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage {
    Missing,
    Changed,
    /// It may be right. Another program can hold it for a moment.
    Unreadable(FileTrouble),
}

impl GameFile {
    /// What the disk says now, if the content is right. Reads the file only if the disk says
    /// something new, and only if it may.
    pub fn check(&self, root: &Path, may_read: bool) -> Result<Stamp, Damage> {
        use io::ErrorKind::{InvalidInput, IsADirectory, NotADirectory, NotFound};

        let path = root.join(&self.path);
        let now = Stamp::of_file(&path).map_err(|error| match error.kind() {
            NotFound | NotADirectory => Damage::Missing,
            IsADirectory | InvalidInput => Damage::Changed,
            _ => Damage::Unreadable(error.into()),
        })?;
        let is_right = self.stamp == Some(now)
            || may_read
                && now.size() == self.size
                && read_sha1(&path).map_err(|error| Damage::Unreadable(error.into()))? == self.sha1;
        is_right.then_some(now).ok_or(Damage::Changed)
    }
}

pub fn read_sha1(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0; 128 << 10];
    let (mut hash, mut reading, mut bytes) = (Sha1::new(), Duration::ZERO, 0);
    loop {
        let started = Instant::now();
        let read = file.read(&mut buffer)?;
        reading += started.elapsed();
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hash.update(&buffer[..read]);
    }
    process_physical_work().observe_io(bytes, reading);
    Ok(hex::encode(hash.finalize()))
}

/// One thread asks the disk about some hundred files as fast as several would. On Apple
/// Silicon more than four slowed it down.
pub fn check_workers(files: usize) -> usize {
    let workers = files.div_ceil(128);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        workers.min(4)
    } else {
        workers
    }
}

/// A folder with game files, and what is known about them. Only one at a time works in it.
#[derive(Clone)]
pub struct GameFolder(Arc<Inner>);

struct Inner {
    root: PathBuf,
    known: HashMap<String, GameFile>,
    reads_all: bool,
    /// Ends with the last work in the folder, also when nobody waits for that work anymore.
    _turn: OwnedMutexGuard<()>,
}

impl GameFolder {
    /// The files that are `known` are read only when the disk says something new about them.
    /// A repair reads them all, because a damaged file can look as before.
    pub async fn open(
        root: PathBuf,
        known: impl IntoIterator<Item = GameFile>,
        is_repair: bool,
    ) -> Self {
        static TURNS: Mutex<BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>> =
            Mutex::new(BTreeMap::new());
        let turn = {
            let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
            turns.entry(root.clone()).or_default().clone()
        };
        let known = known.into_iter().map(|file| (file.path.clone(), file));
        Self(Arc::new(Inner {
            known: known.collect(),
            reads_all: is_repair,
            _turn: turn.lock_owned().await,
            root,
        }))
    }

    pub fn root(&self) -> &Path {
        &self.0.root
    }

    fn parts(&self) -> PathBuf {
        self.0.root.join("downloads")
    }

    /// Runs slow work with the files beside the page. It ends what it began when nobody waits.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> io::Result<T> + Send + 'static,
    ) -> Result<T, DownloadError> {
        let folder = self.clone();
        let done = tokio::task::spawn_blocking(move || work(&folder)).await;
        Ok(done.map_err(io::Error::from)??)
    }

    /// Leaves the files that are right and downloads the others. `done` gets the number of
    /// files that are in their place.
    pub async fn bring(
        &self,
        wanted: Vec<Wanted>,
        done: impl Fn(usize) + Sync,
    ) -> Result<Vec<GameFile>, DownloadError> {
        let (mut files, missing) = self.look(wanted).await?;
        done(files.len());
        self.make_room(&missing)?;
        // Folders stay on the disk in the order they were made, and every Play asks in this one.
        let folders = missing.iter().filter_map(|file| file.path.rsplit_once('/'));
        let mut folders: Vec<_> = folders.map(|(folder, _)| folder.to_owned()).collect();
        folders.dedup();
        self.run(move |library| {
            let make = |folder| fs::create_dir_all(axial_fs::inside(library.root(), folder)?);
            folders.iter().try_for_each(|folder| make(folder))
        })
        .await?;
        let downloads = stream::iter(missing).map(|wanted| self.download(wanted));
        let mut downloads = pin!(downloads.buffer_unordered(PARALLEL));
        while let Some(file) = downloads.try_next().await? {
            files.push(file);
            done(files.len());
        }
        Ok(files)
    }

    /// Downloads what is missing, but leaves it beside the library for the installation. `done`
    /// gets the number of files that are here.
    pub async fn prepare(
        &self,
        wanted: Vec<Wanted>,
        done: impl Fn(usize) + Sync,
    ) -> Result<(), DownloadError> {
        let (files, missing) = self.look(wanted).await?;
        let mut ready = files.len();
        done(ready);
        self.make_room(&missing)?;
        let download = |wanted| async move { self.download_part(&wanted).await };
        let mut downloads = pin!(
            stream::iter(missing)
                .map(download)
                .buffer_unordered(PARALLEL)
        );
        while downloads.try_next().await?.is_some() {
            ready += 1;
            done(ready);
        }
        Ok(())
    }

    fn make_room(&self, missing: &[Wanted]) -> Result<(), DownloadError> {
        if missing.is_empty() {
            return Ok(());
        }
        let parts = self.part("")?;
        let bytes = missing.iter().filter_map(|file| file.size).sum();
        Ok(require_space(&parts, bytes)?)
    }

    /// Which of these files are right, and which are missing.
    async fn look(
        &self,
        wanted: Vec<Wanted>,
    ) -> Result<(Vec<GameFile>, Vec<Wanted>), DownloadError> {
        let wanted: BTreeMap<_, _> = wanted.into_iter().map(|w| (w.path.clone(), w)).collect();
        let wanted: Vec<Wanted> = wanted.into_values().collect();
        let total = wanted.iter().filter_map(|file| file.size);
        if wanted.len() > MAX_FILES
            || wanted.iter().any(|file| file.size > Some(MAX_FILE))
            || total.map(u128::from).sum::<u128>() > u128::from(MAX_TOTAL)
        {
            return Err(DownloadError::metadata("the version is too large"));
        }
        let folder = self.clone();
        let looked = in_parallel(move |workers| {
            let cost = |index: usize| {
                let wanted = &wanted[index];
                let is_known = folder.0.known.contains_key(&wanted.path);
                let is_read = folder.0.reads_all || !is_known;
                let bytes = wanted.size.filter(|_| is_read).unwrap_or(0);
                (64 << 10) + bytes
            };
            let found = workers.run_weighted_ranges(
                wanted.len(),
                check_workers(wanted.len()),
                cost,
                |range| {
                    wanted[range]
                        .iter()
                        .map(|wanted| folder.find(wanted))
                        .collect::<Vec<_>>()
                },
            );
            let (mut files, mut missing) = (Vec::new(), Vec::new());
            for (wanted, found) in wanted.into_iter().zip(found.into_iter().flatten()) {
                match found? {
                    Some(file) => files.push(file),
                    None => missing.push(wanted),
                }
            }
            Ok((files, missing))
        });
        looked.await?
    }

    fn find(&self, wanted: &Wanted) -> io::Result<Option<GameFile>> {
        let path = axial_fs::inside(&self.0.root, &wanted.path)?;
        let Ok(now) = Stamp::of_file(&path) else {
            return Ok(None);
        };
        let known = self.0.known.get(&wanted.path);
        let sha1 = wanted.sha1.as_ref().or(known.map(|known| &known.sha1));
        // Nobody can tell whether a file without a published hash is whole.
        let Some(sha1) = sha1 else {
            return Ok(None);
        };
        let unchanged = known.filter(|known| !self.0.reads_all && known.stamp == Some(now));
        let is_right = match unchanged {
            Some(known) => known.sha1.eq_ignore_ascii_case(sha1),
            None => {
                wanted.size.is_none_or(|size| size == now.size())
                    && read_sha1(&path)?.eq_ignore_ascii_case(sha1)
            }
        };
        if !is_right {
            return Ok(None);
        }
        if wanted.is_program {
            allow_running(&path)?;
        }
        Ok(Some(GameFile {
            path: wanted.path.clone(),
            sha1: sha1.to_ascii_lowercase(),
            size: now.size(),
            stamp: Some(now),
        }))
    }

    async fn download(&self, wanted: Wanted) -> Result<GameFile, DownloadError> {
        let sha1 = self.download_part(&wanted).await?;
        let part = self.parts().join(wanted.part_name());
        self.take(part, wanted.path, sha1, wanted.is_program).await
    }

    /// Downloads a file beside the library and gives its hash.
    async fn download_part(&self, wanted: &Wanted) -> Result<String, DownloadError> {
        if wanted.url.trim().is_empty() {
            return Err(DownloadError::metadata("a file has no download address"));
        }
        let part = self.parts().join(wanted.part_name());
        if let Some(bytes) = bundled_library(&wanted.url) {
            self.run(move |_| write_part(&part, bytes)).await?;
            return Ok(hex::encode(Sha1::digest(bytes)));
        }
        let hash = wanted.hash()?;
        let sha1 = wanted.sha1.clone().unwrap_or_default().to_ascii_lowercase();
        if let Some(packed) = &wanted.packed {
            self.unpack(wanted, packed, part).await?;
            return Ok(sha1);
        }
        let want = Want::new(&wanted.url, wanted.size.unwrap_or(MAX_FILE))
            .size(wanted.size)
            .hash(hash);
        if hash.is_some() && wanted.size.is_some_and(|size| size <= SMALL) {
            if !self.holds(&part, hash).await? {
                let bytes = fetch::fetch(&want).await?;
                self.run(move |_| write_part(&part, &bytes)).await?;
            }
        } else {
            fetch::download(&want, &part, |_| ()).await?;
            if wanted.sha1.is_none() {
                return self.run(move |_| read_sha1(&part)).await;
            }
        }
        Ok(sha1)
    }

    /// Moves a finished file to its place.
    pub async fn take(
        &self,
        from: PathBuf,
        path: String,
        sha1: String,
        is_program: bool,
    ) -> Result<GameFile, DownloadError> {
        self.run(move |folder| folder.place(&from, path, sha1, is_program))
            .await
    }

    fn place(
        &self,
        from: &Path,
        path: String,
        sha1: String,
        is_program: bool,
    ) -> io::Result<GameFile> {
        let target = axial_fs::inside(&self.0.root, &path)?;
        fs::create_dir_all(target.parent().unwrap_or(&self.0.root))?;
        if is_program {
            allow_running(from)?;
        }
        axial_fs::replace(from, &target)?;
        let stamp = Stamp::of_file(&target)?;
        Ok(GameFile {
            path,
            sha1,
            size: stamp.size(),
            stamp: Some(stamp),
        })
    }

    /// Writes a file that Axial made, or that came with something it checked.
    pub async fn write(&self, path: &str, bytes: Vec<u8>) -> Result<GameFile, DownloadError> {
        let path = path.to_owned();
        self.run(move |folder| folder.put(&path, &bytes, false))
            .await
    }

    pub(crate) fn put(&self, path: &str, bytes: &[u8], is_program: bool) -> io::Result<GameFile> {
        let wanted = Wanted {
            path: path.to_owned(),
            sha1: Some(hex::encode(Sha1::digest(bytes))),
            size: Some(bytes.len() as u64),
            is_program,
            ..Wanted::default()
        };
        self.make(wanted, |part| axial_fs::create(part, bytes))
    }

    /// Gives a file of this folder a second place.
    pub async fn copy(&self, from: &GameFile, path: &str) -> Result<GameFile, DownloadError> {
        let source = self.0.root.join(&from.path);
        let wanted = Wanted {
            path: path.to_owned(),
            sha1: Some(from.sha1.clone()),
            size: Some(from.size),
            ..Wanted::default()
        };
        self.run(move |folder| {
            folder.make(wanted, |part| {
                fs::copy(&source, part)?;
                axial_fs::hand_over(&File::options().write(true).open(part)?)
            })
        })
        .await
    }

    /// The file, if it is as the last installation left it.
    pub(crate) fn known(&self, path: String) -> io::Result<Option<GameFile>> {
        self.find(&Wanted {
            path,
            ..Wanted::default()
        })
    }

    /// Takes a file that a tool made. Many tools do not write the same bytes twice, so the file
    /// that another version already has stays.
    pub(crate) fn adopt(&self, from: &Path, path: String) -> io::Result<Option<GameFile>> {
        if let Some(file) = self.known(path.clone())? {
            return Ok(Some(file));
        }
        let sha1 = match read_sha1(from) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            sha1 => sha1?,
        };
        axial_fs::hand_over(&File::options().write(true).open(from)?)?;
        self.place(from, path, sha1, false).map(Some)
    }

    fn make(
        &self,
        wanted: Wanted,
        fill: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<GameFile> {
        if let Some(file) = self.find(&wanted)? {
            return Ok(file);
        }
        let part = self.part(&wanted.part_name())?;
        remove_part(&part)?;
        fill(&part)?;
        let sha1 = wanted.sha1.unwrap_or_default();
        self.place(&part, wanted.path, sha1, wanted.is_program)
    }

    /// Where a file is until it is whole.
    pub(crate) fn part(&self, name: &str) -> io::Result<PathBuf> {
        let parts = self.parts();
        fs::create_dir_all(&parts)?;
        Ok(parts.join(name))
    }

    /// Makes the files safe that were written so far. Only then may a record trust them.
    pub async fn flush(&self) -> Result<(), DownloadError> {
        self.run(|folder| axial_fs::flush(&folder.0.root)).await
    }

    /// Removes what unfinished downloads left.
    pub async fn clear_parts(&self) -> Result<(), DownloadError> {
        self.run(Self::remove_parts).await
    }

    pub(crate) fn remove_parts(&self) -> io::Result<()> {
        axial_fs::remove_tree(&self.parts())
    }

    /// Whether an earlier try finished this part.
    async fn holds(&self, part: &Path, hash: Option<Hash>) -> Result<bool, DownloadError> {
        let part = part.to_owned();
        self.run(move |_| Ok(read_sha1(&part).is_ok_and(|have| Hash::from_hex(&have) == hash)))
            .await
    }

    async fn unpack(
        &self,
        wanted: &Wanted,
        packed: &Packed,
        part: PathBuf,
    ) -> Result<(), DownloadError> {
        let sha1 = wanted.hash()?;
        let hash = Hash::from_hex(&packed.sha1);
        let (Some(Hash::Sha1(sha1)), Some(_)) = (sha1, hash) else {
            return Err(DownloadError::metadata("a packed file has no checksum"));
        };
        if self.holds(&part, wanted.hash()?).await? {
            return Ok(());
        }
        let want = Want::new(&packed.url, packed.size.min(MAX_FILE))
            .size(Some(packed.size))
            .hash(hash);
        let compressed = part.with_extension("lzma");
        fetch::download(&want, &compressed, |_| ()).await?;
        let left = wanted.size.unwrap_or(MAX_FILE);
        let unpack = move || {
            let mut from = io::BufReader::new(File::open(&compressed)?);
            let (file, hash) = (File::create(&part)?, Sha1::new());
            let mut to = Checked { file, hash, left };
            let options = lzma_rs::decompress::Options {
                memlimit: Some(MAX_DICTIONARY),
                ..Default::default()
            };
            lzma_rs::lzma_decompress_with_options(&mut from, &mut to, &options).map_err(
                |error| match error {
                    lzma_rs::error::Error::IoError(error) => error,
                    _ => io::ErrorKind::InvalidData.into(),
                },
            )?;
            axial_fs::hand_over(&to.file)?;
            if <[u8; 20]>::from(to.hash.finalize()) != sha1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            fs::remove_file(compressed)
        };
        // Unpacking keeps a core busy, so it takes turns.
        let request = PhysicalWorkRequest::background(PhysicalIoClass::Read, 0);
        let turn = process_physical_work().admit(request).await;
        let folder = self.clone();
        let unpack = move |_| {
            let _folder = folder;
            unpack()
        };
        let done = turn.map_err(stopped)?.run(unpack).await;
        Ok(done.map_err(stopped)??)
    }
}

const MAX_DICTIONARY: usize = 128 << 20;

struct Checked {
    file: File,
    hash: Sha1,
    left: u64,
}

impl Write for Checked {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.left = match self.left.checked_sub(bytes.len() as u64) {
            Some(left) => left,
            None => return Err(io::ErrorKind::FileTooLarge.into()),
        };
        self.hash.update(bytes);
        self.file.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn write_part(part: &Path, bytes: &[u8]) -> io::Result<()> {
    remove_part(part)?;
    axial_fs::create(part, bytes)
}

fn remove_part(part: &Path) -> io::Result<()> {
    match fs::remove_file(part) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(unix)]
pub(crate) fn allow_running(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)?.permissions().mode();
    if mode & 0o111 == 0o111 {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
pub(crate) fn allow_running(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Runs work that reads many files, when the disk has room for it.
pub(crate) async fn in_parallel<T: Send + 'static>(
    work: impl FnOnce(PhysicalWorkParallelism) -> T + Send + 'static,
) -> Result<T, DownloadError> {
    let request = PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0);
    let turn = process_physical_work().admit(request).await;
    let turn = turn.map_err(stopped)?;
    let done = turn.run_parallel(move |_, workers| work(workers));
    done.await.map_err(stopped)
}

fn stopped(_: PhysicalWorkError) -> DownloadError {
    DownloadError::File(io::ErrorKind::Interrupted.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{Server, serve_files};

    fn wanted(server: &Server, path: &str, bytes: &[u8]) -> Wanted {
        Wanted {
            path: path.to_owned(),
            url: server.url(&format!("/{path}")),
            sha1: Some(hex::encode(Sha1::digest(bytes))),
            size: Some(bytes.len() as u64),
            ..Wanted::default()
        }
    }

    async fn open(root: &Path, known: &[GameFile], is_repair: bool) -> GameFolder {
        GameFolder::open(root.to_owned(), known.to_vec(), is_repair).await
    }

    #[tokio::test]
    async fn only_what_is_missing_or_wrong_is_downloaded() {
        let root = tempfile::tempdir().unwrap();
        let place = root.path();
        let large = vec![7; SMALL as usize + 1];
        let files = [("a/small", b"small".to_vec()), ("b/large", large)];
        let served = files
            .clone()
            .map(|(path, bytes)| (format!("/{path}"), bytes));
        let server = serve_files(|_| served.into());
        let wants = files
            .clone()
            .map(|(path, bytes)| wanted(&server, path, &bytes));

        let folder = open(place, &[], false).await;
        let mut known = folder.bring(wants.to_vec(), |_| ()).await.unwrap();
        known.sort_by(|a, b| a.path.cmp(&b.path));
        for (path, bytes) in &files {
            assert_eq!(&fs::read(place.join(path)).unwrap(), bytes);
        }
        assert_eq!(server.paths().len(), 2);
        drop(folder);

        // It is right, whether or not anything is known about it.
        for known in [&known[..], &[]] {
            let folder = open(place, known, false).await;
            let again = folder.bring(wants.to_vec(), |_| ()).await.unwrap();
            assert_eq!(again.len(), 2);
        }
        assert_eq!(server.paths().len(), 2);

        // Damage that looks as before is what a repair is for.
        fs::write(place.join("a/small"), b"wrong").unwrap();
        known[0].stamp = Some(Stamp::of_file(&place.join("a/small")).unwrap());
        for (is_repair, requests) in [(false, 2), (true, 3)] {
            let folder = open(place, &known, is_repair).await;
            folder.bring(wants.to_vec(), |_| ()).await.unwrap();
            assert_eq!(server.paths().len(), requests);
        }
        assert_eq!(fs::read(place.join("a/small")).unwrap(), b"small");
    }

    #[tokio::test]
    async fn what_was_prepared_is_not_downloaded_again() {
        let root = tempfile::tempdir().unwrap();
        let server = serve_files(|_| vec![("/a".to_owned(), b"bytes".to_vec())]);
        let wants = vec![wanted(&server, "a", b"bytes")];
        let folder = open(root.path(), &[], false).await;
        folder.prepare(wants.clone(), |_| ()).await.unwrap();
        assert!(!root.path().join("a").exists());
        folder.bring(wants, |_| ()).await.unwrap();
        assert_eq!(fs::read(root.path().join("a")).unwrap(), b"bytes");
        assert_eq!(server.paths(), ["/a"]);
    }

    #[tokio::test]
    async fn a_packed_file_must_unpack_to_the_right_one() {
        let root = tempfile::tempdir().unwrap();
        let bytes = b"the same bytes ".repeat(1_000);
        let mut packed = Vec::new();
        lzma_rs::lzma_compress(&mut bytes.as_slice(), &mut packed).unwrap();
        let server = serve_files(|_| vec![("/packed".to_owned(), packed.clone())]);
        let mut want = wanted(&server, "a", &bytes);
        want.packed = Some(Packed {
            url: server.url("/packed"),
            sha1: hex::encode(Sha1::digest(&packed)),
            size: packed.len() as u64,
        });
        let folder = open(root.path(), &[], false).await;
        for wrong in [
            Wanted {
                size: Some(100),
                ..want.clone()
            },
            Wanted {
                sha1: Some("0".repeat(40)),
                ..want.clone()
            },
        ] {
            assert!(folder.bring(vec![wrong], |_| ()).await.is_err());
            assert!(!root.path().join("a").exists());
        }
        folder.bring(vec![want], |_| ()).await.unwrap();
        assert_eq!(fs::read(root.path().join("a")).unwrap(), bytes);
        assert_eq!(
            server.paths().iter().filter(|path| *path == "/a").count(),
            0
        );
    }
}
