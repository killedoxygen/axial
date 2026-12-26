//! Folders that belong to another launcher. Axial only ever reads them: this
//! type has no way to write, and it refuses files that hold sign-ins.

use super::notes::Notes;
use crate::{files::ScopedDirectory, library::GenerationPin};
use axial_fs::{Directory, DirectoryListingState, EntryKind, LeafName, SourceFile};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Most entries one foreign folder may list.
const MAX_ENTRIES: usize = 20_000;
/// CurseForge and ATLauncher describe every mod of a pack with all its versions.
const TEXT_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Outside {
    directory: Directory,
    path: PathBuf,
    /// Keeps the authority behind `directory` open.
    root: GenerationPin,
}

impl Outside {
    /// Opens a folder the system or the player named. Links on the way to it
    /// are followed once, here; nothing below it may be a link.
    pub(super) fn open(root: &GenerationPin, path: &Path) -> io::Result<Self> {
        Self::reopen(root, &path.canonicalize()?)
    }

    /// Opens a folder found earlier. A link that replaced a part of the path
    /// since then is refused.
    pub(super) fn reopen(root: &GenerationPin, path: &Path) -> io::Result<Self> {
        Ok(Self {
            directory: root.admit_foreign_directory(path)?,
            path: path.to_owned(),
            root: root.clone(),
        })
    }

    /// One of Axial's own folders, read with the same care.
    pub(super) fn own(folder: &ScopedDirectory, root: &GenerationPin) -> io::Result<Self> {
        Ok(Self {
            directory: folder.capability().clone(),
            path: folder.read_projection()?,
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

    /// The folders in this one that can be opened.
    pub(super) fn folders(&self) -> io::Result<Vec<Self>> {
        let names = self.names(EntryKind::Directory)?;
        Ok(names
            .iter()
            .filter_map(|name| self.folder(name).ok())
            .collect())
    }

    pub(super) fn has_folder(&self, name: &str) -> bool {
        self.folder(name).is_ok()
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
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.directory.open_source(&leaf(name)?)
    }

    /// The file that a link in this folder stands for.
    pub(super) fn linked(&self, name: &str) -> io::Result<SourceFile> {
        let file = self.path.join(name).canonicalize()?;
        let name = file.file_name().and_then(|name| name.to_str());
        let place = file.parent().zip(name);
        let (folder, name) = place.ok_or(io::ErrorKind::InvalidInput)?;
        Self::reopen(&self.root, folder)?.file(name)
    }

    pub(super) fn read(&self, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        self.file(name)?.read_bounded(limit)
    }

    pub(super) fn text(&self, name: &str) -> io::Result<String> {
        let bytes = self.read(name, TEXT_LIMIT)?;
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    }

    pub(super) fn json<T: serde::de::DeserializeOwned>(&self, name: &str) -> io::Result<T> {
        serde_json::from_str(&self.text(name)?).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    /// Empty when the file is missing or damaged.
    pub(super) fn notes(&self, name: &str) -> Notes {
        self.json(name).unwrap_or_default()
    }

    /// Names in this folder, sorted. Names that are not text are left out:
    /// Axial could not store them.
    pub(super) fn names(&self, kind: EntryKind) -> io::Result<Vec<String>> {
        let listing = self.directory.entries(MAX_ENTRIES)?;
        if listing.state() != DirectoryListingState::Complete {
            return Err(io::ErrorKind::FileTooLarge.into());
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
    LeafName::new(name).map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// Launchers and some mods keep sign-in tokens in these files.
pub(super) fn holds_sign_ins(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name.split('.').find(|part| !part.is_empty()).unwrap_or("");
    stem == "accounts"
        || stem == "ias"
        || stem == "sl_password"
        || stem == "tlauncherprofiles"
        || stem == "tlauncher_profiles"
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
            "TlauncherProfiles.json",
            "tlauncher_profiles.json",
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
