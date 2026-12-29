use crate::EntryKind;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::ops::ControlFlow;
use std::path::Path;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::char::{canonical_combining_class, decompose_canonical};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BindingState {
    Absent,
    Exact,
    Occupied,
}

/// What a `SyncMode` means for one file or directory.
#[derive(Clone, Copy)]
pub(crate) enum Flush {
    Full,
    #[cfg(target_os = "macos")]
    Ordered,
    Never,
}

#[derive(Clone)]
pub(crate) struct PublicationReceipt {
    state: PublicationReceiptState,
    binding: PublicationBinding,
}

#[derive(Clone, Copy)]
enum PublicationReceiptState {
    Attempted,
    #[cfg(unix)]
    ParentsPending,
    #[cfg(unix)]
    Poisoned,
    #[cfg(windows)]
    Reported,
    Committed,
}

#[derive(Clone, Eq, PartialEq)]
struct PublicationBinding {
    // This revision fence assumes the staged handle remains under cooperative ownership. It is
    // not a cryptographic proof against an external same-size, timestamp-restoring writer.
    attempt_id: u64,
    staged_file: Identity,
    sealed_size: u64,
    sealed_stamp: FileStamp,
    source_parent: Identity,
    source_name: OsString,
    destination_parent: Identity,
    destination_name: OsString,
}

impl PublicationReceipt {
    pub(crate) fn is_attempted(&self) -> bool {
        matches!(self.state, PublicationReceiptState::Attempted)
    }

    fn attempted(
        attempt_id: u64,
        staged_file: Identity,
        sealed_size: u64,
        sealed_stamp: FileStamp,
        source_parent: Identity,
        source_name: &OsStr,
        destination_parent: Identity,
        destination_name: &OsStr,
    ) -> Self {
        Self {
            state: PublicationReceiptState::Attempted,
            binding: PublicationBinding {
                attempt_id,
                staged_file,
                sealed_size,
                sealed_stamp,
                source_parent,
                source_name: source_name.to_os_string(),
                destination_parent,
                destination_name: destination_name.to_os_string(),
            },
        }
    }

    #[cfg(unix)]
    fn mark_parents_pending(&mut self) {
        debug_assert!(matches!(self.state, PublicationReceiptState::Attempted));
        self.state = PublicationReceiptState::ParentsPending;
    }

    #[cfg(windows)]
    fn mark_reported(&mut self) {
        debug_assert!(matches!(self.state, PublicationReceiptState::Attempted));
        self.state = PublicationReceiptState::Reported;
    }

    #[cfg(unix)]
    fn mark_poisoned(&mut self) {
        debug_assert!(matches!(
            self.state,
            PublicationReceiptState::Attempted
                | PublicationReceiptState::ParentsPending
                | PublicationReceiptState::Poisoned
        ));
        self.state = PublicationReceiptState::Poisoned;
    }

    fn mark_committed(&mut self) {
        self.state = PublicationReceiptState::Committed;
    }

    fn binding(&self) -> &PublicationBinding {
        &self.binding
    }

    pub(crate) fn matches_attempt(&self, attempt_id: u64) -> bool {
        self.binding().attempt_id == attempt_id
    }

    pub(crate) fn accepts_successor(&self, successor: &Self) -> bool {
        if self.binding() != successor.binding() {
            return false;
        }
        match (self.state, successor.state) {
            (PublicationReceiptState::Attempted, PublicationReceiptState::Attempted) => true,
            #[cfg(unix)]
            (
                PublicationReceiptState::Attempted,
                PublicationReceiptState::ParentsPending
                | PublicationReceiptState::Poisoned
                | PublicationReceiptState::Committed,
            ) => true,
            #[cfg(windows)]
            (PublicationReceiptState::Attempted, PublicationReceiptState::Reported) => true,
            #[cfg(unix)]
            (
                PublicationReceiptState::ParentsPending,
                PublicationReceiptState::ParentsPending
                | PublicationReceiptState::Poisoned
                | PublicationReceiptState::Committed,
            ) => true,
            #[cfg(unix)]
            (PublicationReceiptState::Poisoned, PublicationReceiptState::Poisoned) => true,
            #[cfg(windows)]
            (
                PublicationReceiptState::Reported,
                PublicationReceiptState::Reported | PublicationReceiptState::Committed,
            ) => true,
            (PublicationReceiptState::Committed, PublicationReceiptState::Committed) => true,
            _ => false,
        }
    }

    fn validate_binding(
        binding: &PublicationBinding,
        attempt_id: u64,
        staged_file: Identity,
        source_parent: &DirectoryHandle,
        source_name: &OsStr,
        destination_parent: &DirectoryHandle,
        destination_name: &OsStr,
    ) -> io::Result<()> {
        if attempt_id != binding.attempt_id
            || staged_file != binding.staged_file
            || directory_identity(source_parent)? != binding.source_parent
            || source_name != binding.source_name.as_os_str()
            || directory_identity(destination_parent)? != binding.destination_parent
            || destination_name != binding.destination_name.as_os_str()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "named publication receipt does not match this mutation",
            ));
        }
        Ok(())
    }

    fn validate_exact_revision(binding: &PublicationBinding, staged_file: &File) -> io::Result<()> {
        let (size, stamp) = file_receipt_fields(staged_file)?;
        if size != binding.sealed_size || stamp != binding.sealed_stamp {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged file revision changed after publication preparation",
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    fn validate_content(binding: &PublicationBinding, staged_file: &File) -> io::Result<()> {
        let (size, stamp) = file_receipt_fields(staged_file)?;
        Self::validate_content_observation(binding, size, stamp)
    }

    fn validate_content_observation(
        binding: &PublicationBinding,
        size: u64,
        stamp: FileStamp,
    ) -> io::Result<()> {
        if size != binding.sealed_size || !file_content_stamp_matches(stamp, binding.sealed_stamp) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged file content changed after publication preparation",
            ));
        }
        Ok(())
    }
}

pub(crate) fn prepare_publication(
    attempt_id: u64,
    staged_file: &File,
    sealed_size: u64,
    sealed_stamp: FileStamp,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<PublicationReceipt> {
    let (observed_size, observed_stamp) = file_receipt_fields(staged_file)?;
    if observed_size != sealed_size || observed_stamp != sealed_stamp {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged file revision changed before publication preparation",
        ));
    }
    let staged_file = file_identity(staged_file)?;
    if file_binding_state(source_parent, source_name, staged_file)? != BindingState::Exact {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged file binding changed before publication preparation",
        ));
    }
    Ok(PublicationReceipt::attempted(
        attempt_id,
        staged_file,
        sealed_size,
        sealed_stamp,
        directory_identity(source_parent)?,
        source_name,
        directory_identity(destination_parent)?,
        destination_name,
    ))
}

fn validate_applied_publication(
    staged_file: Identity,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    if file_binding_state(source_parent, source_name, staged_file)? != BindingState::Absent
        || file_binding_state(destination_parent, destination_name, staged_file)?
            != BindingState::Exact
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "named publication topology is not applied",
        ));
    }
    Ok(())
}

pub(crate) struct DirectoryEntries {
    pub(crate) entries: Vec<(OsString, EntryKind)>,
    pub(crate) complete: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisitCompletion {
    Complete,
    Stopped,
    LimitExceeded,
}

pub(crate) enum CreateDirectoryError {
    NoEffect(io::Error),
    #[cfg_attr(
        windows,
        expect(
            dead_code,
            reason = "Windows retains an exact handle for every unclassified directory creation"
        )
    )]
    CreatedUnclassified(io::Error),
    #[cfg(windows)]
    AppliedUnverified {
        error: io::Error,
        retained: DirectoryHandle,
    },
}

pub(crate) enum CreateFileError {
    NoEffect(io::Error),
    AppliedUnverified { error: io::Error, retained: File },
}

pub(crate) enum ParkFileError {
    NoEffect(io::Error),
    AppliedUnverified(io::Error),
}

pub(crate) enum ParkDirectoryError {
    NoEffect(io::Error),
    AppliedUnverified(io::Error),
}

/// Appends the one portable leaf-name equivalence key: full case folding followed by
/// canonical decomposition. Two names are portable aliases exactly when their keys
/// are equal. `bounded` keeps the key and scratch within their reserved capacity and
/// fails rather than allocating.
pub(crate) fn write_portable_key(
    name: &str,
    key: &mut Vec<u8>,
    normalization: &mut Vec<(u8, char)>,
    bounded: bool,
) -> io::Result<()> {
    normalization.clear();
    let mut exhausted = false;
    'folded: for character in name.case_fold() {
        decompose_canonical(character, |decomposed| {
            if bounded && normalization.len() == normalization.capacity() {
                exhausted = true;
                return;
            }
            let class = canonical_combining_class(decomposed);
            normalization.push((class, decomposed));
            if class == 0 {
                return;
            }
            let mut index = normalization.len() - 1;
            while index > 0 && normalization[index - 1].0 > class {
                normalization.swap(index - 1, index);
                index -= 1;
            }
        });
        if exhausted {
            break 'folded;
        }
    }
    if exhausted {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for (_, character) in normalization.iter().copied() {
        let mut encoded = [0_u8; 4];
        let bytes = character.encode_utf8(&mut encoded).as_bytes();
        if bounded {
            extend_preallocated_key(key, bytes)?;
        } else {
            key.extend_from_slice(bytes);
        }
    }
    Ok(())
}

pub(crate) fn portable_key(name: &str) -> Vec<u8> {
    let mut key = Vec::new();
    write_portable_key(name, &mut key, &mut Vec::new(), false)
        .expect("unbounded portable key cannot exhaust its capacity");
    key
}

pub(crate) fn leaf_names_equal(first: &OsStr, second: &OsStr) -> bool {
    if first == second {
        return true;
    }
    if let (Some(first), Some(second)) = (first.to_str(), second.to_str())
        && portable_key(first) == portable_key(second)
    {
        return true;
    }
    native::leaf_names_equal_native(first, second)
}

fn extend_preallocated_key(key: &mut Vec<u8>, bytes: &[u8]) -> io::Result<()> {
    if key.capacity().saturating_sub(key.len()) < bytes.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    key.extend_from_slice(bytes);
    Ok(())
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as native;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;

pub(crate) use native::*;
