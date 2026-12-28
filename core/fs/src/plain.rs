//! Plain files. What a power cut must not take is flushed before it gets its name.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Gives a file or folder another name on the same disk. Nothing may have it yet.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| platform::move_new(from, to))
}

/// Puts a file in the place of the one that may be there.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| fs::rename(from, to))
}

/// Writes a file that does not exist yet. On Windows it is flushed at once, elsewhere
/// `flush` does it for many files together.
pub fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    if cfg!(windows) {
        file.sync_all()?;
    }
    Ok(())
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

/// Whether the disk moves its parts to read from these files. Only such a disk takes this long.
/// Most of seven reads decide, because one alone can be lucky or wait for others. Each is from
/// another file, because within one the arm hardly moves. They go past the memory, which may
/// still hold a new file.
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

/// Asks for a whole file before somebody needs its parts.
pub fn read_ahead(path: &Path) -> io::Result<()> {
    crate::platform::read_ahead(&File::open(path)?)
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

/// Makes safe what was written so far to the disk that holds `path`. Windows has no such
/// call for a player, so there each writer flushes its own file.
pub fn flush(path: &Path) -> io::Result<()> {
    platform::flush(path)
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
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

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

    pub fn flush(_: &Path) -> io::Result<()> {
        Ok(())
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
