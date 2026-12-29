//! Plain files. What a power cut must not take is flushed before it gets its name.

use crate::EntryKind;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Begins the name of a folder that is still being filled. The next start removes it.
pub const UNFINISHED: &str = ".axial-new-";
/// Begins the name of a folder that has left its place. The next start removes it too.
pub const REMOVED: &str = ".axial-removed-";

/// Gives a file or folder another name on the same disk. Nothing may have it yet.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| platform::move_new(from, to)).map_err(|error| match error.raw_os_error() {
        // Windows says this when a program has something open in the folder.
        Some(5) if cfg!(windows) => io::ErrorKind::ResourceBusy.into(),
        _ => error,
    })
}

/// Gives a file or folder the first free name beside a place: `name.old`, `name.old2`.
pub fn move_beside(from: &Path, place: &Path) -> io::Result<()> {
    for number in 1.. {
        let mut name = place.as_os_str().to_owned();
        name.push(".old");
        if number > 1 {
            name.push(number.to_string());
        }
        match move_new(from, Path::new(&name)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            moved => return moved,
        }
    }
    unreachable!("some name is free")
}

/// What lies in a folder. A link to a folder is not one.
pub fn list(folder: &Path) -> io::Result<Vec<(OsString, EntryKind)>> {
    if fs::symlink_metadata(folder)?.is_symlink() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let entries = fs::read_dir(folder)?.map(|entry| {
        let entry = entry?;
        Ok((spelled(entry.file_name()), entry.file_type()?.into()))
    });
    entries.collect()
}

/// A Mac lists accents of an exFAT disk apart from their letters, but removes nothing under
/// such a name. Its other disks take both spellings for the same name.
#[cfg(target_os = "macos")]
fn spelled(name: OsString) -> OsString {
    use unicode_normalization::UnicodeNormalization;
    match name.to_str() {
        Some(text) if !text.is_ascii() => text.nfc().collect::<String>().into(),
        _ => name,
    }
}

#[cfg(not(target_os = "macos"))]
fn spelled(name: OsString) -> OsString {
    name
}

impl From<fs::FileType> for EntryKind {
    fn from(kind: fs::FileType) -> Self {
        match kind {
            kind if kind.is_symlink() => Self::Link,
            kind if kind.is_dir() => Self::Directory,
            kind if kind.is_file() => Self::File,
            _ => Self::Other,
        }
    }
}

/// Puts a file in the place of the one that may be there.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| fs::rename(from, to))
}

/// Opens a file, and nothing else that has its name.
pub fn open(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    File::open(path)
}

/// Reads a file that has at most `limit` bytes.
pub fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// Writes a file that does not exist yet. The next `flush` makes it safe.
pub fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    hand_over(&file)
}

/// Makes a new file for the content of another one. Says whether it is already in there:
/// some disks let two files share what they hold until one of them changes.
pub fn create_clone(from: &File, to: &Path) -> io::Result<(File, bool)> {
    platform::create_clone(from, to)
}

/// A reader sees the old bytes or the new ones, also after a power cut.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut part = path.file_name().unwrap_or_default().to_owned();
    part.push(".part");
    let part = path.with_file_name(part);
    let written = File::create(&part)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| replace(&part, path));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// Removes a file, or a link and not what it leads to.
pub fn remove_file(path: &Path) -> io::Result<()> {
    patiently(|| fs::remove_file(path))
}

/// Whether the disk moves its parts to read from these files. Only such a disk takes this long.
/// Most of seven reads decide, because one alone can be lucky or wait for others. Each is from
/// another file, because within one the arm hardly moves. They go past the memory, which may
/// still hold a new file. Windows then forgets what it had of it, so nobody should need these
/// files soon.
pub fn is_far(files: &[PathBuf]) -> io::Result<bool> {
    #[repr(align(4096))]
    struct Page([u8; 4096]);
    let mut page = Page([0; 4096]);
    let mut options = File::options();
    platform::OpenOptionsExt::custom_flags(&mut options, platform::PAST_MEMORY);
    options.read(true);
    let mut slow = 0;
    for path in (0..7).filter_map(|part| files.get(files.len() * part / 7)) {
        let mut file = options.open(path)?;
        let began = Instant::now();
        let _ = file.read(&mut page.0)?;
        slow += usize::from(began.elapsed() > Duration::from_millis(2));
    }
    Ok(slow > 3)
}

/// Asks for a whole file before somebody needs its parts. Does nothing on macOS.
pub fn read_ahead(path: &Path) -> io::Result<()> {
    platform::read_ahead(&File::open(path)?)
}

/// Removes a folder with all that is in it. A link goes, what it leads to stays.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    patiently(|| match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    })
}

/// Where `relative` lies below `root`. Refuses names that lead out of it, also through a
/// linked folder.
pub fn inside(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let refused = || Err(io::Error::from(io::ErrorKind::InvalidInput));
    let mut path = root.to_owned();
    for name in relative.split('/') {
        if path != root && fs::symlink_metadata(&path).is_ok_and(|found| found.is_symlink()) {
            return refused();
        }
        if matches!(name, "" | "." | "..") || name.contains(['\\', ':', '\0']) {
            return refused();
        }
        path.push(name);
    }
    Ok(path)
}

/// Makes safe what was written so far to the disk that holds this folder, if each writer
/// did `hand_over` its file.
pub fn flush(folder: &Path) -> io::Result<()> {
    platform::flush(folder)
}

/// Windows lets a player flush only one file. So each file goes to the disk first, and the
/// flush of the last one empties the memory of the disk itself. Elsewhere it does nothing.
pub fn hand_over(file: &File) -> io::Result<()> {
    platform::hand_over(file)
}

/// The free space of the disk that holds this folder, if it tells.
pub fn free_space(folder: &Path) -> Option<u64> {
    platform::free_space(folder)
}

/// Virus scanners and indexers on Windows open a new file for a moment, and a folder is
/// not empty while a file in it is still being closed.
fn patiently<T>(action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    for wait in [10, 40, 100, 250, 600, 1_500] {
        match action() {
            Err(error)
                if error.kind() == io::ErrorKind::DirectoryNotEmpty
                    || cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            result => return result,
        }
    }
    action()
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::{fs as unix, io::Errno};
    pub use std::os::unix::fs::OpenOptionsExt;

    #[cfg(target_os = "linux")]
    pub const PAST_MEMORY: i32 = libc::O_DIRECT;
    #[cfg(target_os = "macos")]
    pub const PAST_MEMORY: i32 = 0;

    pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
        let flags = unix::RenameFlags::NOREPLACE;
        match unix::renameat_with(unix::CWD, from, unix::CWD, to, flags) {
            // Not every disk knows this kind of move.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => match fs::symlink_metadata(to) {
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
                Err(error) => Err(error),
            },
            moved => Ok(moved?),
        }
    }

    pub fn hand_over(_: &File) -> io::Result<()> {
        Ok(())
    }

    pub fn free_space(folder: &Path) -> Option<u64> {
        let disk = unix::statvfs(folder).ok()?;
        disk.f_bavail.checked_mul(disk.f_frsize)
    }

    #[cfg(target_os = "macos")]
    pub fn read_ahead(_: &File) -> io::Result<()> {
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub fn read_ahead(file: &File) -> io::Result<()> {
        // The kernel shortens a longer request to about this much.
        const REQUEST: u64 = 128 << 10;
        let length = std::num::NonZeroU64::new(REQUEST);
        for start in (0..file.metadata()?.len()).step_by(REQUEST as usize) {
            unix::fadvise(file, start, length, unix::Advice::WillNeed)?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn create_clone(from: &File, to: &Path) -> io::Result<(File, bool)> {
        use std::os::{macos::fs::MetadataExt, unix::fs::PermissionsExt};
        /// The content is still in iCloud. Reading the file fetches it.
        const SF_DATALESS: u32 = 0x4000_0000;
        // A clone keeps these flags, and a locked file can't be moved or removed.
        const UNSUITED: u32 = libc::UF_IMMUTABLE
            | libc::UF_APPEND
            | libc::SF_IMMUTABLE
            | libc::SF_APPEND
            | SF_DATALESS;
        let found = from.metadata()?;
        if found.st_flags() & UNSUITED != 0
            || unix::fclonefileat(from, unix::CWD, to, unix::CloneFlags::empty()).is_err()
        {
            return Ok((File::create_new(to)?, false));
        }
        // It keeps the permissions too, and the original may be read-only.
        let mode = found.permissions().mode() | 0o600;
        fs::set_permissions(to, fs::Permissions::from_mode(mode))?;
        Ok((File::options().write(true).open(to)?, true))
    }

    #[cfg(target_os = "linux")]
    pub fn create_clone(from: &File, to: &Path) -> io::Result<(File, bool)> {
        let file = File::create_new(to)?;
        let is_whole = unix::ioctl_ficlone(&file, from).is_ok();
        Ok((file, is_whole))
    }

    #[cfg(target_os = "macos")]
    pub fn flush(path: &Path) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn sync_volume_np(path: *const libc::c_char, flags: libc::c_int) -> libc::c_int;
        }
        const FULL_AND_WAIT: libc::c_int = 1 | 2;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        match unsafe { sync_volume_np(name.as_ptr(), FULL_AND_WAIT) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn flush(path: &Path) -> io::Result<()> {
        Ok(unix::syncfs(File::open(path)?)?)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    pub use std::os::windows::fs::OpenOptionsExt;
    pub use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING as PAST_MEMORY;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
        // The long form has no limit of 260 characters.
        let wide = |path: &Path| -> io::Result<Vec<u16>> {
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let parent = fs::canonicalize(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            Ok(parent
                .join(name)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect())
        };
        let (from, to) = (wide(from)?, wide(to)?);
        match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    pub fn read_ahead(file: &File) -> io::Result<()> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY,
                PrefetchVirtualMemory, UnmapViewOfFile, WIN32_MEMORY_RANGE_ENTRY,
            },
            Threading::GetCurrentProcess,
        };
        let size = file.metadata()?.len() as usize;
        let (file, none) = (file.as_raw_handle(), std::ptr::null());
        // Nobody looks into the view, and it is closed again.
        unsafe {
            let mapping = CreateFileMappingW(file, none, PAGE_READONLY, 0, 0, std::ptr::null());
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mapping = OwnedHandle::from_raw_handle(mapping);
            let view = MapViewOfFile(mapping.as_raw_handle(), FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            let range = WIN32_MEMORY_RANGE_ENTRY {
                VirtualAddress: view.Value,
                NumberOfBytes: size,
            };
            let asked = match PrefetchVirtualMemory(GetCurrentProcess(), 1, &range, 0) {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            };
            UnmapViewOfFile(view);
            asked
        }
    }

    /// Only ReFS could share it.
    pub fn create_clone(_: &File, to: &Path) -> io::Result<(File, bool)> {
        Ok((File::create_new(to)?, false))
    }

    pub fn flush(folder: &Path) -> io::Result<()> {
        // Windows removes the file when it closes, also if Axial is killed.
        let mut options = File::options();
        options.write(true).create(true);
        options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        patiently(|| options.open(folder.join(".flush")))?.sync_all()
    }

    pub fn hand_over(file: &File) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        const FLUSH_FLAGS_NO_SYNC: u32 = 2;
        let mut status = unsafe { std::mem::zeroed::<ntapi::ntioapi::IO_STATUS_BLOCK>() };
        let flushed = unsafe {
            ntapi::ntioapi::NtFlushBuffersFileEx(
                file.as_raw_handle().cast(),
                FLUSH_FLAGS_NO_SYNC,
                std::ptr::null_mut(),
                0,
                &mut status,
            )
        };
        // Only NTFS knows this call.
        if flushed < 0 { file.sync_all() } else { Ok(()) }
    }

    pub fn free_space(folder: &Path) -> Option<u64> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, none) = (0, std::ptr::null_mut());
        let asked = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, none, none) };
        (asked != 0).then_some(free)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_name_never_replaces_and_a_write_always_does() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        write(&at("mine"), b"one").unwrap();
        write(&at("other"), b"two").unwrap();
        let taken = move_new(&at("mine"), &at("other")).unwrap_err();
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(at("other")).unwrap(), b"two");
        move_new(&at("mine"), &at("moved")).unwrap();
        write(&at("moved"), b"three").unwrap();
        flush(folder.path()).unwrap();
        assert_eq!(fs::read(at("moved")).unwrap(), b"three");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_lists_accents_in_the_spelling_that_every_disk_finds() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("va\u{308}rld"), b"").unwrap();
        let names = list(folder.path()).unwrap();
        assert_eq!(names, [("v\u{e4}rld".into(), EntryKind::File)]);
        remove_file(&folder.path().join(&names[0].0)).unwrap();
        assert!(list(folder.path()).unwrap().is_empty());
    }

    #[test]
    fn no_name_leads_out_of_its_folder() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(
            inside(root, "a/b.txt").unwrap(),
            root.join("a").join("b.txt")
        );
        for name in ["", "/a", "a//b", "../a", "a/../../b", "a\\b", "C:a", "a/."] {
            assert!(inside(root, name).is_err(), "{name}");
        }
        #[cfg(unix)]
        {
            let elsewhere = tempfile::tempdir().unwrap();
            fs::write(elsewhere.path().join("kept"), b"").unwrap();
            std::os::unix::fs::symlink(elsewhere.path(), root.join("link")).unwrap();
            assert!(inside(root, "link/kept").is_err());
            remove_tree(root).unwrap();
            assert!(elsewhere.path().join("kept").exists());
        }
    }
}
