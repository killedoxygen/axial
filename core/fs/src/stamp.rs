use serde::{Deserialize, Serialize};
use std::{io, path::Path};

/// Identity, size, date and change time. While they stay the same, a file
/// keeps its content, and a folder its entries. The change time is the part
/// nobody can put back: swapping the bytes and restoring the date moves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp(u64, u64, i64, i64);

impl Stamp {
    /// Of a file or folder.
    pub fn of(path: &Path) -> io::Result<Self> {
        read(path).map(|(stamp, _)| stamp)
    }

    /// Of the file that the path leads to, without reading it.
    pub fn of_file(path: &Path) -> io::Result<Self> {
        match read(path)? {
            (stamp, false) => Ok(stamp),
            _ => Err(io::ErrorKind::IsADirectory.into()),
        }
    }

    pub fn of_folder(path: &Path) -> io::Result<Self> {
        match read(path)? {
            (stamp, true) => Ok(stamp),
            _ => Err(io::ErrorKind::NotADirectory.into()),
        }
    }

    pub fn size(&self) -> u64 {
        self.1
    }
}

#[cfg(unix)]
fn read(path: &Path) -> io::Result<(Stamp, bool)> {
    use std::os::unix::fs::MetadataExt;
    let found = std::fs::metadata(path)?;
    if !found.is_dir() && !found.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let date = found
        .mtime()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(found.mtime_nsec());
    let changed = found
        .ctime()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(found.ctime_nsec());
    Ok((
        Stamp(found.ino(), found.size(), date, changed),
        found.is_dir(),
    ))
}

#[cfg(windows)]
fn read(path: &Path) -> io::Result<(Stamp, bool)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_BASIC_INFO, FileBasicInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx,
    };
    let file = open(path)?;
    let mut found = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut found) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // ChangeTime is the Windows change time: restoring the write date
    // after swapping the bytes still moves it.
    let mut basic = unsafe { std::mem::zeroed::<FILE_BASIC_INFO>() };
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let date = found.ftLastWriteTime;
    let stamp = Stamp(
        join(found.nFileIndexHigh, found.nFileIndexLow),
        join(found.nFileSizeHigh, found.nFileSizeLow),
        join(date.dwHighDateTime, date.dwLowDateTime) as i64,
        basic.ChangeTime,
    );
    Ok((
        stamp,
        found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
    ))
}

/// Opens a file or folder only to ask about it.
#[cfg(windows)]
fn open(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

/// Whether this disk dates a folder each time an entry comes, goes or gets another name.
/// FAT and exFAT do not, and a folder on another computer cannot be trusted with it.
#[cfg(target_os = "macos")]
pub fn dates_folders(path: &Path) -> bool {
    rustix::fs::statfs(path).is_ok_and(|disk| {
        let name = disk.f_fstypename.iter().map(|&unit| unit as u8);
        name.take_while(|&unit| unit != 0).eq(*b"apfs")
    })
}

#[cfg(target_os = "linux")]
pub fn dates_folders(path: &Path) -> bool {
    // ext2 to ext4, XFS, Btrfs, F2FS, ZFS, bcachefs and tmpfs.
    const KNOWN: [u32; 7] = [
        0xEF53,
        0x5846_5342,
        0x9123_683E,
        0xF2F5_2010,
        0x2FC1_2FC1,
        0xCA45_1A4E,
        0x0102_1994,
    ];
    rustix::fs::statfs(path).is_ok_and(|disk| KNOWN.contains(&(disk.f_type as u32)))
}

#[cfg(windows)]
pub fn dates_folders(path: &Path) -> bool {
    open(path).is_ok_and(|folder| crate::platform::is_local_ntfs(&folder))
}
