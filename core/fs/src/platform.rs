use crate::EntryKind;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::RwLock;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BindingState {
    Absent,
    Exact,
    Occupied,
}

pub(crate) fn file_binding_state(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<BindingState> {
    match entry_observation(parent, name)? {
        None => Ok(BindingState::Absent),
        Some((EntryKind::File, identity)) if identity == expected => Ok(BindingState::Exact),
        Some(_) => Ok(BindingState::Occupied),
    }
}

pub(crate) fn directory_binding_state(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<BindingState> {
    match entry_observation(parent, name)? {
        None => Ok(BindingState::Absent),
        Some((EntryKind::Directory, identity)) if identity == expected => Ok(BindingState::Exact),
        Some(_) => Ok(BindingState::Occupied),
    }
}

/// What a `SyncMode` means for one file or directory.
#[derive(Clone, Copy)]
pub(crate) enum Flush {
    Full,
    #[cfg(target_os = "macos")]
    Ordered,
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
    // This relies on nobody else writing the staged file. A writer that keeps its size and
    // restores its date would go unnoticed.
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

pub(crate) fn entries(parent: &DirectoryHandle, limit: usize) -> io::Result<DirectoryEntries> {
    let mut entries = Vec::new();
    let completion = visit_entries(parent, limit, |name, kind| {
        entries.push((name.to_os_string(), kind));
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(DirectoryEntries {
        entries,
        complete: completion == VisitCompletion::Complete,
    })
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

pub(crate) const MAX_TREE_CLEAR_DEPTH: usize = 128;
const MAX_TREE_CLEAR_ENTRIES: usize = 1_000_000;

/// Removes everything inside a directory. Links are removed, never followed.
fn clear_directory_children(root: &DirectoryHandle) -> io::Result<()> {
    let mut remaining = MAX_TREE_CLEAR_ENTRIES;
    clear_directory(root, 0, &mut remaining)
}

fn clear_directory(
    directory: &DirectoryHandle,
    depth: usize,
    remaining: &mut usize,
) -> io::Result<()> {
    let listing = entries(directory, *remaining)?;
    if !listing.complete {
        return Err(io::Error::other(
            "directory tree entry count exceeds bounded capacity",
        ));
    }
    *remaining -= listing.entries.len();
    for (name, kind) in listing.entries {
        let (observed_kind, identity) = entry_observation(directory, &name)?
            .ok_or_else(|| binding_changed("directory tree entry disappeared before admission"))?;
        if observed_kind != kind {
            return Err(binding_changed(
                "directory tree entry changed classification",
            ));
        }
        if kind != EntryKind::Directory {
            remove_tree_leaf(directory, &name, kind, identity)?;
            continue;
        }
        if depth == MAX_TREE_CLEAR_DEPTH {
            return Err(io::Error::other(
                "directory tree depth exceeds bounded capacity",
            ));
        }
        let (child, child_identity) = open_directory(directory, &name)?;
        if child_identity != identity {
            return Err(binding_changed(
                "directory tree child changed before admission",
            ));
        }
        clear_directory(&child, depth + 1, remaining)?;
        remove_tree_directory(directory, &name, &child, identity)?;
    }
    Ok(())
}

const LEASE_NAME_CLASS_VALIDATION_ATTEMPTS: usize = 4;

fn validate_lease_binding(
    root: &RootGuard,
    name: &OsStr,
    handle: &File,
    expected: Identity,
    name_class_revision: &RwLock<Option<DirectoryStamp>>,
) -> io::Result<()> {
    validate_root(root)?;
    validate_lease_file(root, name, handle, expected)?;
    validate_cached_lease_name_class(root, name, handle, expected, name_class_revision)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum LeaseNameClassState {
    Absent,
    Exact,
    Invalid,
}

fn observe_lease_name_class(root: &RootGuard, name: &OsStr) -> io::Result<LeaseNameClassState> {
    let mut matching = 0_usize;
    let mut exact = false;
    let completion = visit_entries(
        &root.handle,
        crate::MAX_DIRECTORY_LIST_ENTRIES,
        |candidate, kind| {
            if leaf_names_equal(candidate, name) {
                matching += 1;
                exact = matching == 1 && candidate == name && kind == EntryKind::File;
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    if completion != VisitCompletion::Complete {
        return Err(binding_changed(
            "application root lease enumeration exceeded its bound",
        ));
    }
    Ok(match matching {
        0 => LeaseNameClassState::Absent,
        1 if exact => LeaseNameClassState::Exact,
        _ => LeaseNameClassState::Invalid,
    })
}

fn validate_lease_name_class(root: &RootGuard, name: &OsStr) -> io::Result<Option<DirectoryStamp>> {
    for attempt in 0..LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
        let revision = directory_revision(&root.handle)?;
        let state = observe_lease_name_class(root, name)?;
        if directory_revision(&root.handle)? != revision {
            if attempt + 1 == LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "application root lease name remained unstable during root churn",
                ));
            }
            continue;
        }
        return match state {
            LeaseNameClassState::Exact => Ok(Some(revision)),
            LeaseNameClassState::Absent => Ok(None),
            LeaseNameClassState::Invalid => Err(binding_changed(
                "application root lease has an aliased or noncanonical name",
            )),
        };
    }
    unreachable!("lease name-class retry loop has a non-zero bound")
}

fn validate_cached_lease_name_class(
    root: &RootGuard,
    name: &OsStr,
    handle: &File,
    expected: Identity,
    cached_revision: &RwLock<Option<DirectoryStamp>>,
) -> io::Result<()> {
    let observed_revision = directory_revision(&root.handle)?;
    if cached_revision
        .read()
        .map_err(|_| io::Error::other("lease name-class proof lock is poisoned"))?
        .as_ref()
        == Some(&observed_revision)
    {
        return Ok(());
    }
    let mut cached_revision = cached_revision
        .write()
        .map_err(|_| io::Error::other("lease name-class proof lock is poisoned"))?;
    for attempt in 0..LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
        validate_lease_file(root, name, handle, expected)?;
        let revision = directory_revision(&root.handle)?;
        if cached_revision.as_ref() == Some(&revision) {
            return Ok(());
        }
        *cached_revision = None;
        let state = observe_lease_name_class(root, name)?;
        validate_lease_file(root, name, handle, expected)?;
        if directory_revision(&root.handle)? != revision {
            if attempt + 1 == LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "application root lease name remained unstable during root churn",
                ));
            }
            continue;
        }
        if state != LeaseNameClassState::Exact {
            return Err(binding_changed(
                "application root lease has an aliased or noncanonical name",
            ));
        }
        *cached_revision = Some(revision);
        return Ok(());
    }
    unreachable!("lease name-class retry loop has a non-zero bound")
}

fn binding_changed(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Whether two names are the same name on some disk.
pub(crate) fn leaf_names_equal(first: &OsStr, second: &OsStr) -> bool {
    if first == second {
        return true;
    }
    if let (Some(first), Some(second)) = (first.to_str(), second.to_str())
        && first.case_fold().nfd().eq(second.case_fold().nfd())
    {
        return true;
    }
    native::leaf_names_equal_native(first, second)
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as native;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;

#[cfg(all(unix, any(test, feature = "test-support")))]
pub use native::install_publication_directory_sync_test_outcomes;
pub(crate) use native::*;
