//! Folders that belong to another launcher. Axial only ever reads them: this
//! type has no way to write, and it refuses files that hold sign-ins.

use super::notes::Notes;
use crate::library::GenerationPin;
use axial_fs::EntryKind;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

/// CurseForge and ATLauncher describe every mod of a pack with all its versions.
const TEXT_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Outside {
    path: PathBuf,
    /// Axial's own folder, which is no other launcher's.
    root: GenerationPin,
}

impl Outside {
    /// Opens a folder the system or the player named. Links on the way to it
    /// are followed once, here; nothing below it may be a link.
    pub(super) fn open(root: &GenerationPin, path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        if path.starts_with(root.read_projection()?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !path.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self::own(&path, root))
    }

    /// One of Axial's own folders, read with the same care.
    pub(super) fn own(path: &Path, root: &GenerationPin) -> Self {
        Self {
            path: path.to_owned(),
            root: root.clone(),
        }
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

    /// Where an entry of this folder lies. Launchers' own files say many of the names.
    fn entry(&self, name: &str) -> io::Result<(PathBuf, fs::FileType)> {
        let mut parts = Path::new(name).components();
        let (Some(Component::Normal(_)), None) = (parts.next(), parts.next()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let path = self.path.join(name);
        let kind = fs::symlink_metadata(&path)?.file_type();
        Ok((path, kind))
    }

    pub(super) fn folder(&self, name: &str) -> io::Result<Self> {
        match self.entry(name)? {
            (path, kind) if kind.is_dir() => Ok(Self::own(&path, &self.root)),
            _ => Err(io::ErrorKind::NotADirectory.into()),
        }
    }

    /// The folders in this one.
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
        self.file(name).ok()
    }

    /// Where a file lies that this folder really has.
    pub(super) fn file(&self, name: &str) -> io::Result<PathBuf> {
        match self.entry(name)? {
            _ if holds_sign_ins(name) => Err(io::ErrorKind::PermissionDenied.into()),
            (path, kind) if kind.is_file() => Ok(path),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    /// The file that a link in this folder stands for.
    pub(super) fn linked(&self, name: &str) -> io::Result<PathBuf> {
        let file = self.path.join(name).canonicalize()?;
        let name = file.file_name().and_then(|name| name.to_str());
        let place = file.parent().zip(name);
        let (folder, name) = place.ok_or(io::ErrorKind::InvalidInput)?;
        self.elsewhere(folder)?.file(name)
    }

    pub(super) fn read(&self, name: &str, limit: u64) -> io::Result<Vec<u8>> {
        axial_fs::read(&self.file(name)?, limit)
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
        let entries = axial_fs::list(&self.path)?.into_iter();
        let names = entries.filter(|(_, found)| *found == kind);
        let mut names: Vec<_> = names
            .filter_map(|(name, _)| name.into_string().ok())
            .collect();
        names.sort_unstable();
        Ok(names)
    }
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
