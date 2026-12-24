//! Folders that belong to another launcher. Axial only ever reads them: this
//! type has no way to write, and it refuses files that hold sign-ins.

use crate::library::ApplicationRootPin;
use axial_fs::{Directory, DirectoryListingState, EntryKind, LeafName, SourceFile};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Most entries one foreign folder may list.
const MAX_ENTRIES: usize = 20_000;

#[derive(Clone)]
pub(super) struct Outside {
    directory: Directory,
    path: PathBuf,
    /// Keeps the authority behind `directory` open.
    root: ApplicationRootPin,
}

impl Outside {
    /// Opens a folder the system or the player named. Links on the way to it
    /// are followed once, here; nothing below it may be a link.
    pub(super) fn open(root: &ApplicationRootPin, path: &Path) -> io::Result<Self> {
        Self::reopen(root, &path.canonicalize()?)
    }

    /// Opens a folder found earlier. A link that replaced a part of the path
    /// since then is refused.
    pub(super) fn reopen(root: &ApplicationRootPin, path: &Path) -> io::Result<Self> {
        Ok(Self {
            directory: root.admit_foreign_directory(path)?,
            path: path.to_owned(),
            root: root.clone(),
        })
    }

    /// Opens a folder that this launcher keeps somewhere else.
    pub(super) fn elsewhere(&self, path: &Path) -> io::Result<Self> {
        Self::open(&self.root, path)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn folder_name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    pub(super) fn directory(&self) -> &Directory {
        &self.directory
    }

    pub(super) fn folder(&self, name: &str) -> io::Result<Self> {
        Ok(Self {
            directory: self.directory.open_directory(&leaf(name)?)?,
            path: self.path.join(name),
            root: self.root.clone(),
        })
    }

    pub(super) fn has_file(&self, name: &str) -> bool {
        self.file(name).is_ok()
    }

    /// Where a picture lies that this folder really has.
    pub(super) fn picture(&self, name: &str) -> Option<PathBuf> {
        self.has_file(name).then(|| self.path.join(name))
    }

    pub(super) fn file(&self, name: &str) -> io::Result<SourceFile> {
        if holds_sign_ins(name) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "files with sign-ins are never opened",
            ));
        }
        self.directory.open_source(&leaf(name)?)
    }

    pub(super) fn read(&self, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        self.file(name)?.read_bounded(limit)
    }

    pub(super) fn json<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        limit: u64,
    ) -> io::Result<T> {
        let bytes = self.read(name, limit)?;
        let text = bytes
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(bytes.as_slice());
        serde_json::from_slice(text).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "the launcher's file is damaged")
        })
    }

    /// Names in this folder, sorted. Names that are not text are left out:
    /// Axial could not store them.
    pub(super) fn names(&self, kind: EntryKind) -> io::Result<Vec<String>> {
        let listing = self.directory.entries(MAX_ENTRIES)?;
        if listing.state() != DirectoryListingState::Complete {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "the folder holds too many entries",
            ));
        }
        let mut names = listing
            .entries()
            .iter()
            .filter(|entry| entry.kind() == kind)
            .filter_map(|entry| entry.utf8_name().map(str::to_owned))
            .collect::<Vec<_>>();
        names.sort_unstable();
        Ok(names)
    }
}

fn leaf(name: &str) -> io::Result<LeafName> {
    LeafName::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the name is not usable"))
}

/// Launchers and some mods keep sign-in tokens in these files.
pub(super) fn holds_sign_ins(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name.split('.').find(|part| !part.is_empty()).unwrap_or("");
    stem == "accounts"
        || stem == "ias"
        || stem == "sl_password"
        || stem.ends_with("_accounts")
        || stem.starts_with("launcher_accounts")
        || stem.starts_with("launcher_msa_credentials")
        || stem.starts_with("launcher_profiles") && !name.ends_with(".json")
}

#[cfg(test)]
mod tests {
    use super::holds_sign_ins;

    #[test]
    fn sign_in_files_are_recognised_by_name() {
        for name in [
            "accounts.json",
            "Accounts.json",
            "launcher_accounts.json",
            "launcher_accounts_microsoft_store.json",
            "launcher_msa_credentials.bin",
            "launcher_msa_credentials_microsoft_store.bin",
            "microsoft_accounts.json",
            "ias.json",
            ".ias",
            ".sl_password",
        ] {
            assert!(holds_sign_ins(name), "{name}");
        }
        for name in [
            "options.txt",
            "servers.dat",
            "launcher_profiles.json",
            "accounting.json",
            "bias.toml",
        ] {
            assert!(!holds_sign_ins(name), "{name}");
        }
    }
}
