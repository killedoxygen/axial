//! The application profile: path admission and its identity marker.
use crate::{
    library::{GenerationPin, LibraryLifecycle},
    public::APPLICATION_ID,
};
use axial_fs::{Directory, FileCreateOutcome, FileCreateResolution, LeafName, Outcome, Resolution};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub const MARKER: &str = ".axial-profile";
/// A development build leaves this file to start over with an empty profile.
pub const RESET: &str = ".axial-reset";
/// What Axial itself keeps at the top of a profile.
const OWN: &str = ".axial-";
const MARKER_LIMIT: u64 = 4096;
const INVALID: &str = "Use an absolute profile directory.";
const UNKNOWN: &str =
    "The selected directory is not an Axial profile. Existing files have been preserved.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    application_id: String,
    profile_id: Uuid,
}

fn identity(marker: &[u8]) -> Option<Uuid> {
    let identity: Identity = serde_json::from_slice(marker).ok()?;
    (identity.application_id == APPLICATION_ID && !identity.profile_id.is_nil())
        .then_some(identity.profile_id)
}

fn marker_name() -> LeafName {
    LeafName::new(MARKER).expect("fixed profile marker")
}

/// Read and validate the marker through the retained application root.
fn marker(pin: &GenerationPin) -> io::Result<Vec<u8>> {
    pin.read_projection()?;
    let bytes = pin
        .directory()?
        .open_file(&marker_name())?
        .read_bounded(MARKER_LIMIT)?;
    identity(&bytes)
        .map(|_| bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "profile marker is invalid"))
}

/// An admitted profile path whose identity is bound once its root is open.
pub struct Profile {
    root: PathBuf,
    id: Uuid,
    /// `None` for an absent or empty directory that becomes a new profile.
    marker: Option<Vec<u8>>,
}

impl Profile {
    /// Path admission only reads. A refusal leaves no filesystem effect, so an
    /// unrelated directory never receives a root lease or marker.
    pub fn admit(requested: &Path) -> Result<Self, &'static str> {
        if !requested.is_absolute()
            || requested
                .components()
                .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        {
            return Err(INVALID);
        }
        // Resolve the existing ancestor before creating anything.
        let mut ancestor = requested;
        let mut missing = Vec::new();
        while !ancestor.try_exists().map_err(|_| UNKNOWN)? {
            missing.push(ancestor.file_name().ok_or(INVALID)?);
            ancestor = ancestor.parent().ok_or(INVALID)?;
        }
        let mut root = fs::canonicalize(ancestor).map_err(|_| UNKNOWN)?;
        root.extend(missing.iter().rev());
        if root.parent().is_none() || std::env::home_dir().is_some_and(|home| root == home) {
            return Err(INVALID);
        }
        let marker = if missing.is_empty() {
            existing_marker(&root)?
        } else {
            None
        };
        let id = match &marker {
            Some(bytes) => identity(bytes).ok_or(UNKNOWN)?,
            None => Uuid::new_v4(),
        };
        Ok(Self { root, id, marker })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Empties the profile if a development build asked for it. Nothing in it
    /// may be open yet.
    pub fn finish_reset(&self) -> io::Result<()> {
        let request = self.root.join(RESET);
        if !request.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if is_own(&entry) {
                continue;
            }
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        fs::remove_file(request)
    }

    /// Bind the admitted identity through the opened root: an existing marker
    /// must be unchanged and a new one is published without replacement.
    pub fn bind(&self, library: &LibraryLifecycle) -> Result<(), &'static str> {
        let pin = library.admit().map_err(|_| UNKNOWN)?;
        match &self.marker {
            Some(expected) => (marker(&pin).ok().as_ref() == Some(expected))
                .then_some(())
                .ok_or(UNKNOWN),
            None => {
                pin.read_projection().map_err(|_| UNKNOWN)?;
                let identity = Identity {
                    application_id: APPLICATION_ID.into(),
                    profile_id: self.id,
                };
                let bytes = serde_json::to_vec(&identity).map_err(|_| UNKNOWN)?;
                publish_marker(&pin.directory().map_err(|_| UNKNOWN)?, &bytes)
            }
        }
    }
}

fn is_own(entry: &fs::DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| name.starts_with(OWN))
}

fn existing_marker(root: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    if !fs::symlink_metadata(root).map_err(|_| UNKNOWN)?.is_dir() {
        return Err(UNKNOWN);
    }
    let marker = root.join(MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MARKER_LIMIT => {
            let mut bytes = Vec::new();
            fs::File::open(&marker)
                .and_then(|file| file.take(MARKER_LIMIT + 1).read_to_end(&mut bytes))
                .map_err(|_| UNKNOWN)?;
            (bytes.len() as u64 <= MARKER_LIMIT)
                .then_some(Some(bytes))
                .ok_or(UNKNOWN)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // The very first start can have ended before it wrote its marker.
            let foreign = fs::read_dir(root)
                .map_err(|_| UNKNOWN)?
                .any(|entry| !entry.is_ok_and(|entry| is_own(&entry)));
            (!foreign).then_some(None).ok_or(UNKNOWN)
        }
        _ => Err(UNKNOWN),
    }
}

fn publish_marker(root: &Directory, bytes: &[u8]) -> Result<(), &'static str> {
    let mut stage = match root.create_stage() {
        FileCreateOutcome::Created(stage) => stage,
        FileCreateOutcome::NoEffect(_) => return Err(UNKNOWN),
        FileCreateOutcome::AppliedUnverified(obligation) => match obligation.reconcile() {
            FileCreateResolution::Created(stage) => stage,
            FileCreateResolution::NoEffect(_) | FileCreateResolution::Indeterminate(_) => {
                return Err(UNKNOWN);
            }
        },
    };
    stage.write_all(bytes).map_err(|_| UNKNOWN)?;
    let sealed = stage.seal().map_err(|_| UNKNOWN)?;
    match sealed.promote_no_replace(root, root, &marker_name()) {
        Outcome::Applied(_) => Ok(()),
        Outcome::NoEffect { .. } => Err(UNKNOWN),
        Outcome::AppliedUnverified(obligation) => match obligation.reconcile() {
            Resolution::Applied(_) => Ok(()),
            Resolution::NoEffect(_) | Resolution::Indeterminate(_) => Err(UNKNOWN),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary() -> tempfile::TempDir {
        tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
    }

    fn open(profile: &Profile) -> LibraryLifecycle {
        let id = crate::library::LibraryId::parse(&profile.id().to_string()).unwrap();
        LibraryLifecycle::open_with_id(profile.root(), id).unwrap()
    }

    #[test]
    fn identity_persists_and_unknown_or_installed_paths_are_refused_without_effects() {
        let temporary = temporary();
        let isolated = temporary.path().join("replacement");
        let first = Profile::admit(&isolated).unwrap();
        let library = open(&first);
        first.bind(&library).unwrap();
        drop(library);
        let written = fs::read(isolated.join(MARKER)).unwrap();
        let second = Profile::admit(&isolated).unwrap();
        assert_eq!(second.id(), first.id());
        let library = open(&second);
        second.bind(&library).unwrap();
        assert_eq!(marker(&library.admit().unwrap()).unwrap(), written);

        fs::write(isolated.join("metadata.sqlite"), "old").unwrap();
        fs::create_dir_all(isolated.join("instances/one")).unwrap();
        second.finish_reset().unwrap();
        assert!(isolated.join("metadata.sqlite").exists());
        fs::write(isolated.join(RESET), "").unwrap();
        second.finish_reset().unwrap();
        assert!(!isolated.join("metadata.sqlite").exists());
        assert!(!isolated.join("instances").exists() && !isolated.join(RESET).exists());
        assert_eq!(Profile::admit(&isolated).unwrap().id(), first.id());

        // An exit before the marker was written.
        fs::remove_file(isolated.join(MARKER)).unwrap();
        assert!(Profile::admit(&isolated).is_ok());
        drop(library);

        let unknown = temporary.path().join("unknown");
        fs::create_dir(&unknown).unwrap();
        fs::write(unknown.join("keep.txt"), "user data").unwrap();
        assert!(Profile::admit(&unknown).is_err());
        assert_eq!(fs::read_dir(&unknown).unwrap().count(), 1);
        assert!(Profile::admit(Path::new("relative-profile")).is_err());
    }

    #[test]
    fn a_marker_changed_after_admission_is_not_bound() {
        let temporary = temporary();
        let root = temporary.path().join("replacement");
        let first = Profile::admit(&root).unwrap();
        let library = open(&first);
        first.bind(&library).unwrap();
        drop(library);
        let admitted = Profile::admit(&root).unwrap();
        let replaced = format!(
            "{{\"application_id\":\"{APPLICATION_ID}\",\"profile_id\":\"{}\"}}",
            Uuid::new_v4()
        );
        fs::write(root.join(MARKER), replaced).unwrap();
        let library = open(&admitted);
        assert!(admitted.bind(&library).is_err());
    }
}
