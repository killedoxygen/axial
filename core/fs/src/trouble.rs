use std::io;

/// Why the system refused work on files, and what the player can do about it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FileTrouble {
    #[error("The disk is full. Free some space and try again.")]
    DiskFull,
    #[error("Another program is using one of the files. Close it and try again.")]
    InUse,
    #[error(
        "Axial isn't allowed to use one of the files. Check the permissions of the folder and try again."
    )]
    NotAllowed,
    #[error("A file or folder is missing. Put it back and try again.")]
    Missing,
    #[error("Some files couldn't be read or saved. Restart Axial and try again.")]
    Unknown,
}

impl From<&io::Error> for FileTrouble {
    fn from(error: &io::Error) -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
            // Rust has no kind for these.
            let in_use = [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION];
            if error
                .raw_os_error()
                .is_some_and(|code| in_use.contains(&(code as u32)))
            {
                return Self::InUse;
            }
        }
        error.kind().into()
    }
}

impl From<io::Error> for FileTrouble {
    fn from(error: io::Error) -> Self {
        (&error).into()
    }
}

impl From<io::ErrorKind> for FileTrouble {
    fn from(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy => Self::InUse,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Self::NotAllowed,
            io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Unknown,
        }
    }
}
