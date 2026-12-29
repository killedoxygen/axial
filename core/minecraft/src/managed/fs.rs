use crate::loaders::types::LoaderError;
use crate::portable_path::{PortableFileName, PortablePathKey, PortableRelativePath};
use axial_fs::{
    Directory, DirectoryCreateOutcome, DirectoryEntry, DirectoryIdentity, DirectoryListingState,
    DirectoryMoveOutcome, DirectoryMoveReceipt, DirectoryMoveReceiptOutcome, DirectoryParkOutcome,
    DirectoryRemovalOutcome, DirectoryRevision, DirectoryTreeRemovalOutcome, EffectOwner,
    EntryKind, ExpectedFileContent, FileCapability, FileCreateOutcome, FileMoveOutcome,
    FileMoveReceipt, FileMoveReceiptOutcome, FileParkOutcome, FilePromotionOutcome,
    FilePromotionReceipt, FilePromotionReceiptOutcome, FileRemovalOutcome, FileReplaceReceipt,
    FileReplaceReceiptOutcome, LeafName, ParkedFile, ROOT_LEASE_NAME, RootSession,
    SealedStagedFile, StageDiscardOutcome, StagedFile, SyncMode,
};
use sha1::{Digest as _, Sha1};
use sha2::Sha256;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::hash::Hasher;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

mod workspace;

fn refused(why: impl Into<String>) -> LoaderError {
    LoaderError::Io(io::Error::other(why.into()))
}

pub use workspace::{ManagedWorkspace, PublishedUse};

pub(crate) const MAX_MANAGED_DIRECTORY_ENTRIES: usize = 4096;
const MAX_MANAGED_READ_BYTES: u64 = 512 << 20;
const MAX_MANAGED_GUARDED_REMOVAL_BYTES: u64 = 1 << 30;
const MAX_MANAGED_TREE_OPERATION_ENTRIES: usize = 100_000;
const MAX_MANAGED_TREE_OPERATION_DEPTH: usize = 64;
const MAX_MANAGED_TREE_NAME_CANDIDATES: usize = 100;
const MAX_MANAGED_EFFECT_CONTINUATIONS: usize = 256;

#[derive(Clone)]
pub(crate) struct ManagedDir {
    inner: Arc<ManagedDirInner>,
}

struct ManagedDirInner {
    directory: Directory,
    identity: DirectoryIdentity,
    root: Arc<ManagedRoot>,
    operation_pin: Option<Arc<ManagedOperationPin>>,
    path: PathBuf,
    is_root: bool,
}

pub(super) enum ManagedExactChildCleanup {
    Done,
    Known(ManagedDir),
}

struct ManagedRoot {
    anchor: Directory,
    effects: EffectOwner,
    effect_transition: Mutex<()>,
    continuations: Mutex<ManagedEffectContinuations>,
    file_identities: Mutex<ManagedFileIdentities>,
    /// Full SHA-1 digests this process computed, keyed by the exact hashed revision.
    verified_sha1: Mutex<HashMap<axial_fs::FileRevisionObservation, [u8; 20]>>,
    #[cfg(test)]
    file_identity_comparisons: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    directory_revalidations: std::sync::atomic::AtomicUsize,
    _session: Option<RootSession>,
    // Application admission outlives every descendant and native effect owner.
    _retained: Option<Arc<dyn Send + Sync>>,
}

struct ManagedEffectContinuations {
    next_id: u64,
    receipts: BTreeMap<u64, ManagedEffectContinuation>,
}

enum ManagedEffectContinuation {
    FilePromotion(FilePromotionReceipt),
    FileReplace(FileReplaceReceipt),
    FileMove {
        receipt: FileMoveReceipt,
        identity: Arc<ManagedFileProof>,
    },
    DirectoryMove(DirectoryMoveReceipt),
    TreeDirectoryMove {
        receipt: DirectoryMoveReceipt,
        parent: ManagedDirDescriptor,
        stage_name: PortableFileName,
        stage: ManagedDirDescriptor,
    },
    TreeCleanup {
        parent: ManagedDirDescriptor,
        stage_name: PortableFileName,
        stage: ManagedDirDescriptor,
    },
}

struct ManagedDirDescriptor {
    directory: Directory,
    identity: DirectoryIdentity,
    path: PathBuf,
    is_root: bool,
}

struct ManagedEffectTransition<'a> {
    root: &'a Arc<ManagedRoot>,
    _guard: MutexGuard<'a, ()>,
}

struct ManagedFileProof {
    capability: Mutex<Option<FileCapability>>,
}

/// Bounds retained digests; clearing only forces later full hashes.
const MAX_VERIFIED_SHA1_REVISIONS: usize = 1 << 16;

/// Interned proofs keyed by captured file identity; dead entries are swept in amortized passes.
#[derive(Default)]
struct ManagedFileIdentities {
    buckets: HashMap<u64, Vec<Weak<ManagedFileProof>>>,
    entries: usize,
    sweep_at: usize,
}

impl ManagedFileIdentities {
    fn bucket(&mut self, candidate: &FileCapability) -> &mut Vec<Weak<ManagedFileProof>> {
        if self.entries >= self.sweep_at {
            self.buckets.retain(|_, bucket| {
                bucket.retain(|identity| identity.strong_count() > 0);
                !bucket.is_empty()
            });
            self.entries = self.buckets.values().map(Vec::len).sum();
            self.sweep_at = self.entries.saturating_mul(2).max(64);
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        candidate.hash_captured_identity(&mut hasher);
        let bucket = self.buckets.entry(hasher.finish()).or_default();
        let live = bucket.len();
        bucket.retain(|identity| identity.strong_count() > 0);
        self.entries -= live - bucket.len();
        bucket
    }
}

#[derive(Clone)]
pub(crate) struct ManagedFileIdentity {
    proof: Arc<ManagedFileProof>,
    _operation_pin: Option<Arc<ManagedOperationPin>>,
}

impl PartialEq for ManagedFileIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.proof, &other.proof)
    }
}

impl Eq for ManagedFileIdentity {}

impl std::fmt::Debug for ManagedFileIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedFileIdentity")
            .finish_non_exhaustive()
    }
}

/// A bounded snapshot for checking several siblings. Ambiguity only
/// invalidates lookups of the colliding key, just as in a single lookup.
#[derive(PartialEq, Eq)]
pub(crate) struct ManagedChildNames(HashMap<PortablePathKey, Option<String>>);

impl ManagedChildNames {
    pub(crate) fn contains_exact(&self, name: &str) -> Result<bool, LoaderError> {
        match self.0.get(&portable_key(name)?) {
            None => Ok(false),
            Some(Some(actual)) if actual == name => Ok(true),
            _ => Err(refused("managed directory contains a portable path alias")),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ManagedLibraryBinding(axial_fs::DirectoryFilesystemIdentity);

impl std::fmt::Debug for ManagedLibraryBinding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedLibraryBinding")
            .finish_non_exhaustive()
    }
}

pub struct ManagedLibraryRoot {
    authority: Arc<ManagedLibraryAuthority>,
}

struct ManagedLibraryAuthority {
    root: ManagedDir,
    admission: Arc<ManagedLibraryAdmissionVerifier>,
    lifecycle: Arc<ManagedAuthorityLifecycle>,
    published: Arc<workspace::Published>,
}

struct ManagedLibraryAdmissionVerifier {
    current: ManagedLibraryAdmission,
    root_identity: axial_fs::DirectoryFilesystemIdentity,
}

enum ManagedLibraryAdmission {
    Root(Arc<ManagedRoot>),
    #[cfg(any(test, feature = "test-support"))]
    Retained(Directory),
}

struct ManagedAuthorityLifecycle {
    state: Mutex<ManagedAuthorityLifecycleState>,
}

struct ManagedAuthorityLifecycleState {
    open: bool,
}

struct ManagedOperationPin {
    admission: Option<Arc<ManagedLibraryAdmissionVerifier>>,
    _retained: Option<Arc<dyn Send + Sync>>,
}

#[derive(Clone)]
pub struct ManagedLibraryOperation {
    authority: Arc<ManagedLibraryAuthority>,
    pin: Arc<ManagedOperationPin>,
}

#[cfg(any(test, feature = "test-support"))]
pub struct ManagedLibraryTestAuthority {
    operation: ManagedLibraryOperation,
    _root: ManagedLibraryRoot,
}

#[derive(Clone)]
pub struct ManagedLibraryWitness {
    authority: Weak<ManagedLibraryAuthority>,
    retained: Option<Arc<dyn Send + Sync>>,
}

impl std::fmt::Debug for ManagedLibraryRoot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedLibraryRoot")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ManagedLibraryOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedLibraryOperation")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ManagedLibraryWitness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedLibraryWitness")
            .finish_non_exhaustive()
    }
}

impl Drop for ManagedLibraryRoot {
    fn drop(&mut self) {
        self.authority.close();
    }
}

impl ManagedOperationPin {
    fn verify_admission(&self) -> io::Result<()> {
        match &self.admission {
            Some(admission) => admission.verify(),
            None => Ok(()),
        }
    }
}

impl ManagedAuthorityLifecycle {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ManagedAuthorityLifecycleState { open: true }),
        })
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.open = false;
    }

    fn acquire_pin(
        &self,
        admission: Option<Arc<ManagedLibraryAdmissionVerifier>>,
    ) -> io::Result<Arc<ManagedOperationPin>> {
        let state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("managed authority lifecycle lock was poisoned"))?;
        if !state.open {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "managed authority generation is retiring",
            ));
        }
        Ok(Arc::new(ManagedOperationPin {
            admission,
            _retained: None,
        }))
    }
}

fn verify_operation_admission(pin: &Option<Arc<ManagedOperationPin>>) -> io::Result<()> {
    match pin {
        Some(pin) => pin.verify_admission(),
        None => Ok(()),
    }
}

pub(crate) struct ManagedFileGuard {
    directory: Directory,
    name: LeafName,
    identity: ManagedFileIdentity,
    revision: axial_fs::FileRevision,
    size: u64,
    _operation_pin: Option<Arc<ManagedOperationPin>>,
}

impl std::fmt::Debug for ManagedFileGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedFileGuard")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl ManagedFileGuard {
    pub(crate) fn size(&self) -> u64 {
        self.size
    }
}

#[derive(Debug)]
pub(crate) enum ManagedCreateOnlyWriteFailure {
    BeforePromotion(LoaderError),
    PromotionAttempted {
        final_guard: Option<ManagedFileGuard>,
    },
}

impl ManagedCreateOnlyWriteFailure {}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ManagedDirectoryMoveFailure {
    BeforeMove,
    MoveAttempted,
}

#[derive(Debug)]
pub(crate) enum ManagedGuardedFileMoveFailure {
    NoEffect,
    AppliedUnsettled,
    Indeterminate,
}

/// Directories changed by moves that deferred parent sync. Each is synced once, before
/// the batch is reported durable; the retained handle count stays bounded.
#[derive(Default)]
pub(crate) struct ManagedDeferredDirectorySyncs {
    directories: Vec<ManagedDir>,
}

impl ManagedDeferredDirectorySyncs {
    fn record(&mut self, directory: &ManagedDir) {
        if !self
            .directories
            .iter()
            .any(|retained| retained.inner.path == directory.inner.path)
        {
            self.directories.push(directory.clone());
        }
    }
}

#[derive(Debug)]
pub(crate) enum FileRemovalFailure {
    NoEffect(LoaderError),
    AppliedUnsettled(LoaderError),
    Indeterminate(LoaderError),
}

impl std::fmt::Debug for ManagedDir {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedDir")
            .field("path", &self.inner.path)
            .finish_non_exhaustive()
    }
}

impl ManagedRoot {
    fn new(directory: &Directory, effects: EffectOwner, session: Option<RootSession>) -> Arc<Self> {
        Arc::new(Self {
            anchor: directory.clone(),
            effects,
            effect_transition: Mutex::new(()),
            continuations: Mutex::new(ManagedEffectContinuations {
                next_id: 1,
                receipts: BTreeMap::new(),
            }),
            file_identities: Mutex::default(),
            verified_sha1: Mutex::default(),
            #[cfg(test)]
            file_identity_comparisons: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            directory_revalidations: std::sync::atomic::AtomicUsize::new(0),
            // RootSession remains last so owner/capability fields are released first.
            _session: session,
            _retained: None,
        })
    }

    fn transition(self: &Arc<Self>) -> ManagedEffectTransition<'_> {
        ManagedEffectTransition {
            root: self,
            _guard: self
                .effect_transition
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        }
    }

    fn require_transition(&self, transition: &ManagedEffectTransition<'_>) {
        assert!(std::ptr::eq(self, Arc::as_ptr(transition.root)));
    }

    /// Clears first what an earlier call left. One refused file fails its own install, not
    /// everything after it.
    fn require_settled(self: &Arc<Self>) -> Result<(), LoaderError> {
        let transition = self.transition();
        if self.require_settled_locked(&transition).is_ok() {
            return Ok(());
        }
        self.settle_locked(&transition)
    }

    fn require_settled_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
    ) -> Result<(), LoaderError> {
        self.require_transition(transition);
        if !self
            .continuations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .receipts
            .is_empty()
        {
            return Err(unsettled(
                "managed filesystem terminal decision remains unclaimed",
            ));
        }
        self.effects.require_settled().map_err(LoaderError::Io)
    }

    fn retain_continuation_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        continuation: ManagedEffectContinuation,
    ) {
        self.require_transition(transition);
        let mut continuations = self
            .continuations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if continuations.receipts.len() >= MAX_MANAGED_EFFECT_CONTINUATIONS {
            drop(continuations);
            fail_stop_linear(continuation);
        }
        let id = continuations.next_id;
        let Some(next_id) = continuations.next_id.checked_add(1) else {
            drop(continuations);
            fail_stop_linear(continuation);
        };
        if continuations.receipts.contains_key(&id) {
            drop(continuations);
            fail_stop_linear(continuation);
        }
        continuations.next_id = next_id;
        continuations.receipts.insert(id, continuation);
    }

    fn settle(self: &Arc<Self>) -> Result<(), LoaderError> {
        let transition = self.transition();
        self.settle_locked(&transition)
    }

    fn settle_locked(
        self: &Arc<Self>,
        transition: &ManagedEffectTransition<'_>,
    ) -> Result<(), LoaderError> {
        self.require_transition(transition);
        let _initial_settlement = self.effects.settle();
        let pending = {
            let mut continuations = self
                .continuations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut continuations.receipts)
        };
        let mut unresolved = BTreeMap::new();
        for (id, continuation) in pending {
            if let Some(continuation) = continuation.claim(transition) {
                unresolved.insert(id, continuation);
            }
        }
        {
            let mut continuations = self
                .continuations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (id, continuation) in unresolved {
                if continuations.receipts.contains_key(&id) {
                    drop(continuations);
                    fail_stop_linear(continuation);
                }
                continuations.receipts.insert(id, continuation);
            }
        }
        let final_settlement = self.effects.settle();
        let final_truth = self.require_settled_locked(transition);
        final_settlement.map_err(LoaderError::Io)?;
        final_truth
    }

    fn verified_sha1(&self, revision: &axial_fs::FileRevision) -> Option<[u8; 20]> {
        self.verified_sha1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&revision.observation())
            .copied()
    }

    fn hash_revision(
        &self,
        file: &FileCapability,
        revision: &axial_fs::FileRevision,
        reverify: bool,
        check: impl FnMut() -> Result<(), LoaderError>,
    ) -> Result<([u8; 20], bool), LoaderError> {
        if reverify && let Some(digest) = self.verified_sha1(revision) {
            return Ok((digest, true));
        }
        hash_file(file, revision, check).map(|digest| (digest, false))
    }

    fn record_verified_sha1(&self, revision: &axial_fs::FileRevision, digest: [u8; 20]) {
        let mut verified = self
            .verified_sha1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if verified.len() >= MAX_VERIFIED_SHA1_REVISIONS {
            verified.clear();
        }
        verified.insert(revision.observation(), digest);
    }

    fn intern_file(
        &self,
        candidate: FileCapability,
        operation_pin: Option<Arc<ManagedOperationPin>>,
    ) -> ManagedFileIdentity {
        let mut identities = self
            .file_identities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bucket = identities.bucket(&candidate);
        for retained in bucket.iter().filter_map(Weak::upgrade) {
            let matches = retained
                .capability
                .lock()
                .ok()
                .and_then(|capability| {
                    capability
                        .as_ref()
                        .filter(|value| value.could_be_same_file(&candidate))
                        .map(|value| {
                            #[cfg(test)]
                            self.file_identity_comparisons
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            value.same_file(&candidate)
                        })
                })
                .transpose()
                .ok()
                .flatten()
                .unwrap_or(false);
            if matches {
                return ManagedFileIdentity {
                    proof: retained,
                    _operation_pin: operation_pin,
                };
            }
        }
        let proof = Arc::new(ManagedFileProof {
            capability: Mutex::new(Some(candidate)),
        });
        bucket.push(Arc::downgrade(&proof));
        identities.entries += 1;
        ManagedFileIdentity {
            proof,
            _operation_pin: operation_pin,
        }
    }

    fn retain_linear_locked<T, R>(
        &self,
        transition: &ManagedEffectTransition<'_>,
        carrier: T,
        retain: impl Fn(&EffectOwner, T) -> Result<R, axial_fs::EffectOwnerRetentionError<T>>,
    ) -> R {
        self.require_transition(transition);
        let (error, carrier) = match retain(&self.effects, carrier) {
            Ok(retained) => return retained,
            Err(failure) => failure.into_parts(),
        };
        if error.kind() != io::ErrorKind::WouldBlock {
            fail_stop_linear(carrier);
        }
        let _ = self.effects.settle();
        match retain(&self.effects, carrier) {
            Ok(retained) => retained,
            Err(failure) => {
                let (_, carrier) = failure.into_parts();
                fail_stop_linear(carrier)
            }
        }
    }
}

fn fail_stop_linear<T>(carrier: T) -> ! {
    let _carrier = carrier;
    std::process::abort()
}

impl ManagedEffectContinuation {
    fn claim(self, transition: &ManagedEffectTransition<'_>) -> Option<Self> {
        match self {
            Self::FilePromotion(receipt) => match receipt.claim() {
                FilePromotionReceiptOutcome::Pending(receipt) => Some(Self::FilePromotion(receipt)),
                FilePromotionReceiptOutcome::Applied(file) => {
                    drop(file);
                    None
                }
                FilePromotionReceiptOutcome::NoEffect(staged) => {
                    retain_stage_discard_locked(transition, staged.discard());
                    None
                }
            },
            Self::FileReplace(receipt) => match receipt.claim() {
                FileReplaceReceiptOutcome::Pending(receipt) => Some(Self::FileReplace(receipt)),
                FileReplaceReceiptOutcome::Applied((current, displaced)) => {
                    drop(current);
                    if let Some(displaced) = displaced {
                        retain_parked_file_removal_locked(transition, displaced);
                    }
                    None
                }
                FileReplaceReceiptOutcome::NoEffect((staged, destination)) => {
                    drop(destination);
                    retain_stage_discard_locked(transition, staged.discard());
                    None
                }
            },
            Self::FileMove { receipt, identity } => match receipt.claim() {
                FileMoveReceiptOutcome::Pending(receipt) => {
                    Some(Self::FileMove { receipt, identity })
                }
                FileMoveReceiptOutcome::Applied(file) | FileMoveReceiptOutcome::NoEffect(file) => {
                    replace_file_proof_capability(&identity, file);
                    None
                }
            },
            Self::DirectoryMove(receipt) => match receipt.claim() {
                DirectoryMoveReceiptOutcome::Pending(receipt) => Some(Self::DirectoryMove(receipt)),
                DirectoryMoveReceiptOutcome::Applied(directory)
                | DirectoryMoveReceiptOutcome::NoEffect(directory) => {
                    drop(directory);
                    None
                }
            },
            Self::TreeDirectoryMove {
                receipt,
                parent,
                stage_name,
                stage,
            } => match receipt.claim() {
                DirectoryMoveReceiptOutcome::Pending(receipt) => Some(Self::TreeDirectoryMove {
                    receipt,
                    parent,
                    stage_name,
                    stage,
                }),
                DirectoryMoveReceiptOutcome::Applied(directory) => {
                    drop((directory, parent, stage_name, stage));
                    None
                }
                DirectoryMoveReceiptOutcome::NoEffect(directory) => {
                    drop(directory);
                    retain_tree_cleanup(transition, parent, stage_name, stage)
                }
            },
            Self::TreeCleanup {
                parent,
                stage_name,
                stage,
            } => retain_tree_cleanup(transition, parent, stage_name, stage),
        }
    }
}

fn retain_tree_cleanup(
    transition: &ManagedEffectTransition<'_>,
    parent: ManagedDirDescriptor,
    stage_name: PortableFileName,
    stage: ManagedDirDescriptor,
) -> Option<ManagedEffectContinuation> {
    let exact_descriptor = !stage.is_root
        && stage.path == parent.path.join(stage_name.as_str())
        && parent.directory.identity().ok() == Some(parent.identity);
    if !exact_descriptor {
        return Some(ManagedEffectContinuation::TreeCleanup {
            parent,
            stage_name,
            stage,
        });
    }
    let Ok(stage_leaf) = leaf(stage_name.as_str()) else {
        return Some(ManagedEffectContinuation::TreeCleanup {
            parent,
            stage_name,
            stage,
        });
    };
    let opened = match parent.directory.open_directory(&stage_leaf) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => {
            return Some(ManagedEffectContinuation::TreeCleanup {
                parent,
                stage_name,
                stage,
            });
        }
    };
    let opened_identity = match opened.identity() {
        Ok(identity) => identity,
        Err(_) => {
            return Some(ManagedEffectContinuation::TreeCleanup {
                parent,
                stage_name,
                stage,
            });
        }
    };
    if opened_identity != stage.identity {
        return None;
    }
    let parent_directory = parent.restore(transition.root);
    let stage_directory = stage.restore_with(opened, transition.root);
    let cleanup = parent_directory.retain_child_tree_removal_locked(transition, &stage_directory);
    if cleanup.is_err() {
        Some(ManagedEffectContinuation::TreeCleanup {
            parent,
            stage_name,
            stage,
        })
    } else {
        None
    }
}

fn retain_stage_discard_locked(
    transition: &ManagedEffectTransition<'_>,
    outcome: StageDiscardOutcome,
) {
    if let StageDiscardOutcome::AppliedUnverified(obligation) = outcome {
        transition.root.retain_linear_locked(
            transition,
            obligation,
            EffectOwner::retain_stage_discard,
        );
    }
}

fn retain_parked_file_removal_locked(transition: &ManagedEffectTransition<'_>, parked: ParkedFile) {
    match parked.remove() {
        FileRemovalOutcome::Applied(()) => {}
        FileRemovalOutcome::NoEffect { item: parked, .. } => {
            transition.root.retain_linear_locked(
                transition,
                parked,
                EffectOwner::retain_parked_file_removal,
            );
        }
        FileRemovalOutcome::AppliedUnverified(obligation) => {
            transition.root.retain_linear_locked(
                transition,
                obligation,
                EffectOwner::retain_file_removal,
            );
        }
    }
}

impl ManagedDirDescriptor {
    fn capture(directory: &ManagedDir) -> Self {
        Self {
            directory: directory.inner.directory.clone(),
            identity: directory.inner.identity,
            path: directory.inner.path.clone(),
            is_root: directory.inner.is_root,
        }
    }

    fn restore(&self, root: &Arc<ManagedRoot>) -> ManagedDir {
        self.restore_with(self.directory.clone(), root)
    }

    fn restore_with(&self, directory: Directory, root: &Arc<ManagedRoot>) -> ManagedDir {
        ManagedDir::from_directory_inner(
            directory,
            self.identity,
            root.clone(),
            None,
            self.path.clone(),
            self.is_root,
        )
    }
}

impl ManagedFileIdentity {
    fn replace_capability(&self, file: FileCapability) {
        replace_file_proof_capability(&self.proof, file);
    }

    fn pinless_proof(&self) -> Arc<ManagedFileProof> {
        Arc::clone(&self.proof)
    }

    fn mark_unsettled(&self) {
        *self
            .proof
            .capability
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn matches(&self, file: &FileCapability) -> io::Result<bool> {
        verify_operation_admission(&self._operation_pin)?;
        let capability = self
            .proof
            .capability
            .lock()
            .map_err(|_| io::Error::other("managed file identity lock was poisoned"))?;
        let matches = capability
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "managed file move is unsettled")
            })?
            .same_file(file)?;
        drop(capability);
        verify_operation_admission(&self._operation_pin)?;
        Ok(matches)
    }

    fn with_capability<T>(
        &self,
        operation: impl FnOnce(&FileCapability) -> Result<T, LoaderError>,
    ) -> Result<T, LoaderError> {
        verify_operation_admission(&self._operation_pin)?;
        let capability = self
            .proof
            .capability
            .lock()
            .map_err(|_| refused("managed file identity lock was poisoned".to_string()))?;
        let value = operation(
            capability
                .as_ref()
                .ok_or_else(|| unsettled("managed file move remains unsettled"))?,
        )?;
        drop(capability);
        verify_operation_admission(&self._operation_pin)?;
        Ok(value)
    }
}

fn replace_file_proof_capability(proof: &ManagedFileProof, file: FileCapability) {
    *proof
        .capability
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(file);
}

fn refresh_moved_file_guard(
    guard: &mut ManagedFileGuard,
    destination: &ManagedDir,
    destination_name: LeafName,
    file: FileCapability,
) -> Result<(), ()> {
    let revision = match file.revision() {
        Ok(revision) => revision,
        Err(_) => {
            guard.identity.replace_capability(file);
            return Err(());
        }
    };
    if !revision.has_same_rename_stable_metadata(&guard.revision) {
        guard.identity.replace_capability(file);
        return Err(());
    }
    guard.identity.replace_capability(file);
    guard.directory = destination.inner.directory.clone();
    guard.name = destination_name;
    guard.revision = revision;
    Ok(())
}

fn hash_file(
    file: &FileCapability,
    revision: &axial_fs::FileRevision,
    mut check: impl FnMut() -> Result<(), LoaderError>,
) -> Result<[u8; 20], LoaderError> {
    let mut reader = file.reader(revision.size())?;
    let mut observed = 0_u64;
    let mut hasher = Sha1::new();
    let mut chunk = vec![0_u8; revision.size().clamp(1, 64 * 1024) as usize];
    while observed < revision.size() {
        check()?;
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        observed = observed
            .checked_add(read as u64)
            .ok_or_else(|| refused("managed guarded hash size overflowed".to_string()))?;
        hasher.update(&chunk[..read]);
    }
    check()?;
    reader.finish()?;
    file.validate_revision(revision)?;
    if observed != revision.size() {
        return Err(refused(
            "managed guarded hash source changed size".to_string(),
        ));
    }
    Ok(hasher.finalize().into())
}

impl ManagedDir {
    pub(crate) fn available_bytes(&self) -> Option<u64> {
        self.inner.root.anchor.available_bytes()
    }

    fn with_operation_pin(&self, pin: Arc<ManagedOperationPin>) -> Self {
        Self::from_directory_inner(
            self.inner.directory.clone(),
            self.inner.identity,
            Arc::clone(&self.inner.root),
            Some(pin),
            self.inner.path.clone(),
            self.inner.is_root,
        )
    }

    pub(crate) fn from_directory(
        directory: Directory,
        effects: EffectOwner,
    ) -> Result<Self, LoaderError> {
        Self::from_directory_with_session_and_path(directory, effects, None, PathBuf::new())
    }

    fn from_directory_with_session_and_path(
        directory: Directory,
        effects: EffectOwner,
        session: Option<RootSession>,
        path: PathBuf,
    ) -> Result<Self, LoaderError> {
        let identity = match directory.identity() {
            Ok(identity) => identity,
            Err(error) => {
                drop(effects);
                drop(directory);
                drop(session);
                return Err(error.into());
            }
        };
        if effects.anchor_identity() != identity {
            drop(effects);
            drop(directory);
            drop(session);
            return Err(refused(
                "managed effect owner is not anchored at the admitted root".to_string(),
            ));
        }
        let root = ManagedRoot::new(&directory, effects, session);
        Ok(Self::from_directory_inner(
            directory, identity, root, None, path, true,
        ))
    }

    fn from_directory_inner(
        directory: Directory,
        identity: DirectoryIdentity,
        root: Arc<ManagedRoot>,
        operation_pin: Option<Arc<ManagedOperationPin>>,
        path: PathBuf,
        is_root: bool,
    ) -> Self {
        Self {
            inner: Arc::new(ManagedDirInner {
                directory,
                identity,
                root,
                operation_pin,
                path,
                is_root,
            }),
        }
    }

    fn child_from_directory(&self, name: &str, directory: Directory) -> Result<Self, LoaderError> {
        verify_operation_admission(&self.inner.operation_pin)?;
        let identity = directory.identity()?;
        let child = Self::from_directory_inner(
            directory,
            identity,
            self.inner.root.clone(),
            self.inner.operation_pin.clone(),
            self.inner.path.join(name),
            false,
        );
        child.revalidate()?;
        Ok(child)
    }

    fn child_from_directory_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        name: &str,
        directory: Directory,
    ) -> Result<Self, LoaderError> {
        self.inner.root.require_transition(transition);
        verify_operation_admission(&self.inner.operation_pin)?;
        let identity = directory.identity()?;
        let child = Self::from_directory_inner(
            directory,
            identity,
            self.inner.root.clone(),
            self.inner.operation_pin.clone(),
            self.inner.path.join(name),
            false,
        );
        child.revalidate_locked(transition)?;
        Ok(child)
    }

    pub(crate) fn revalidate(&self) -> Result<(), LoaderError> {
        #[cfg(test)]
        self.inner
            .root
            .directory_revalidations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        verify_operation_admission(&self.inner.operation_pin)?;
        self.inner.root.require_settled()?;
        self.revalidate_locked_root()?;
        verify_operation_admission(&self.inner.operation_pin)?;
        Ok(())
    }

    /// Runs read-only observations of this root session in one validation
    /// window; effects keep their own validation. An observation's own error
    /// takes precedence over a failed closing validation.
    pub(crate) fn observe_validated<T, E>(
        &self,
        observe: impl FnOnce() -> Result<T, E>,
        closing_error: impl FnOnce(LoaderError) -> E,
    ) -> Result<T, E> {
        self.validation_window(false, observe, closing_error)
    }

    /// Runs file effects and observations of this root session in one batch
    /// validation window; a displacement fails the batch when it closes.
    /// Directory rebinding effects keep their own validation.
    pub(crate) fn batch_validated<T, E>(
        &self,
        work: impl FnOnce() -> Result<T, E>,
        closing_error: impl FnOnce(LoaderError) -> E,
    ) -> Result<T, E> {
        self.validation_window(true, work, closing_error)
    }

    fn validation_window<T, E>(
        &self,
        batch: bool,
        observe: impl FnOnce() -> Result<T, E>,
        closing_error: impl FnOnce(LoaderError) -> E,
    ) -> Result<T, E> {
        let mut observed = None;
        let directory = &self.inner.directory;
        let work = || observed = Some(observe());
        let closing = if batch {
            directory.batch_validated(work)
        } else {
            directory.observe_validated(work)
        };
        match (observed, closing) {
            (Some(Err(error)), _) => Err(error),
            (Some(Ok(value)), Ok(())) => Ok(value),
            (_, Err(error)) => Err(closing_error(error.into())),
            (None, Ok(())) => Err(closing_error(LoaderError::Io(io::Error::other(
                "managed observation did not run",
            )))),
        }
    }

    fn observe<T>(
        &self,
        observe: impl FnOnce() -> Result<T, LoaderError>,
    ) -> Result<T, LoaderError> {
        self.observe_validated(observe, |error| error)
    }

    pub(crate) fn settle(&self) -> Result<(), LoaderError> {
        verify_operation_admission(&self.inner.operation_pin)?;
        self.inner.root.settle()?;
        self.revalidate_locked_root()?;
        verify_operation_admission(&self.inner.operation_pin)?;
        Ok(())
    }

    fn revalidate_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
    ) -> Result<(), LoaderError> {
        self.inner.root.require_transition(transition);
        verify_operation_admission(&self.inner.operation_pin)?;
        self.revalidate_locked_root()?;
        verify_operation_admission(&self.inner.operation_pin)?;
        Ok(())
    }

    fn revalidate_locked_root(&self) -> Result<(), LoaderError> {
        if self.inner.directory.identity()? != self.inner.identity {
            return Err(refused(
                "managed directory capability changed identity".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn before_sync(&self) -> SyncMode<'_> {
        SyncMode::Before(&self.inner.directory)
    }

    pub(crate) fn sync(&self) -> Result<(), LoaderError> {
        self.sync_with(SyncMode::Full)
    }

    pub(crate) fn sync_with(&self, sync: SyncMode<'_>) -> Result<(), LoaderError> {
        self.revalidate()?;
        self.inner.directory.sync_with(sync)?;
        self.revalidate()
    }

    pub(crate) fn open_child(&self, name: &str) -> Result<Self, LoaderError> {
        self.observe(|| {
            let name_leaf = leaf(name)?;
            self.revalidate()?;
            let directory = self.inner.directory.open_directory(&name_leaf)?;
            self.child_from_directory(name, directory)
        })
    }

    pub(crate) fn open_child_if_exists(&self, name: &str) -> Result<Option<Self>, LoaderError> {
        match self.exact_entry_kind(name)? {
            None => Ok(None),
            Some(EntryKind::Directory) => self.open_child(name).map(Some),
            Some(_) => Err(refused("managed child is not a directory".to_string())),
        }
    }

    pub(crate) fn open_observed_child(&self, entry: &DirectoryEntry) -> Result<Self, LoaderError> {
        self.observe(|| {
            self.revalidate()?;
            let (name, directory) = self.open_observed_child_parts(entry)?;
            self.child_from_directory(name, directory)
        })
    }

    fn open_observed_child_parts<'a>(
        &self,
        entry: &'a DirectoryEntry,
    ) -> Result<(&'a str, Directory), LoaderError> {
        let name = entry
            .utf8_name()
            .ok_or_else(|| refused("managed directory contains a non-UTF-8 name".to_string()))?;
        PortableFileName::new_exact(name)
            .map_err(|_| refused("managed directory contains a non-portable name".to_string()))?;
        let directory = self.inner.directory.open_observed_directory(entry)?;
        Ok((name, directory))
    }

    pub(crate) fn open_or_create_child(&self, name: &str) -> Result<Self, LoaderError> {
        self.create_child(name, true, SyncMode::Full)
    }

    pub(crate) fn create_child_new(&self, name: &str) -> Result<Self, LoaderError> {
        self.create_child_new_with_sync(name, SyncMode::Full)
    }

    pub(crate) fn create_child_new_with_sync(
        &self,
        name: &str,
        sync: SyncMode<'_>,
    ) -> Result<Self, LoaderError> {
        self.create_child(name, false, sync)
    }

    fn create_child(
        &self,
        name: &str,
        open_existing: bool,
        sync: SyncMode<'_>,
    ) -> Result<Self, LoaderError> {
        let name_leaf = leaf(name)?;
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)?;
        self.revalidate_locked(&transition)?;
        if self.exact_entry_kind_locked(&transition, name)?.is_some() {
            if !open_existing {
                return Err(LoaderError::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "managed child already exists",
                )));
            }
            let directory = self.inner.directory.open_directory(&name_leaf)?;
            return self.child_from_directory_locked(&transition, name, directory);
        }
        match self.inner.directory.create_directory(&name_leaf) {
            DirectoryCreateOutcome::Created(directory) => {
                self.inner.directory.sync_with(sync)?;
                self.child_from_directory_locked(&transition, name, directory)
            }
            DirectoryCreateOutcome::NoEffect(error)
                if open_existing && error.kind() == io::ErrorKind::AlreadyExists =>
            {
                if self.exact_entry_kind_locked(&transition, name)?.is_none() {
                    return Err(error.into());
                }
                let directory = self.inner.directory.open_directory(&name_leaf)?;
                self.child_from_directory_locked(&transition, name, directory)
            }
            DirectoryCreateOutcome::NoEffect(error) => Err(error.into()),
            DirectoryCreateOutcome::CreatedUnclassified {
                error,
                preservation,
            } => {
                if let Err(preservation) = preservation.acknowledge_preserved() {
                    root.retain_linear_locked(
                        &transition,
                        preservation,
                        EffectOwner::retain_directory_create_preservation,
                    );
                    root.settle_locked(&transition)?;
                }
                Err(LoaderError::Io(error))
            }
            DirectoryCreateOutcome::AppliedUnverified(obligation) => {
                root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_directory_create_completion,
                );
                root.settle_locked(&transition)?;
                Err(unsettled("managed child creation remains unsettled"))
            }
        }
    }

    fn listing(&self, limit: usize) -> Result<Vec<DirectoryEntry>, LoaderError> {
        self.observe(|| {
            self.revalidate()?;
            self.listing_after_revalidation(limit)
        })
    }

    fn listing_after_revalidation(&self, limit: usize) -> Result<Vec<DirectoryEntry>, LoaderError> {
        if limit == 0 || limit > MAX_MANAGED_TREE_OPERATION_ENTRIES {
            return Err(refused(
                "managed directory listing bound is invalid".to_string(),
            ));
        }
        // The root lease consumes an entry, but cannot enlarge the native bound.
        let requested = limit
            .saturating_add(usize::from(self.inner.is_root))
            .min(axial_fs::MAX_DIRECTORY_LIST_ENTRIES);
        let listing = self.inner.directory.entries(requested)?;
        if listing.state() != DirectoryListingState::Complete {
            return Err(refused(
                "managed directory exceeds its listing bound".to_string(),
            ));
        }
        let mut entries = listing.into_entries();
        if self.inner.is_root {
            entries.retain(|entry| entry.name() != ROOT_LEASE_NAME);
        }
        if entries.len() > limit {
            return Err(refused(
                "managed directory exceeds its listing bound".to_string(),
            ));
        }
        verify_operation_admission(&self.inner.operation_pin)?;
        Ok(entries)
    }

    pub(crate) fn entries_bounded(&self, limit: usize) -> Result<Vec<OsString>, LoaderError> {
        self.listing(limit).map(|entries| {
            entries
                .into_iter()
                .map(|entry| entry.name().to_owned())
                .collect()
        })
    }

    pub(crate) fn passive_revision(&self) -> Result<axial_fs::DirectoryRevision, LoaderError> {
        self.revalidate()?;
        let revision = self.inner.directory.revision()?;
        self.revalidate()?;
        Ok(revision)
    }

    pub(crate) fn portable_child_names(&self) -> Result<ManagedChildNames, LoaderError> {
        let entries = self.entries_bounded(MAX_MANAGED_DIRECTORY_ENTRIES)?;
        let mut names = HashMap::new();
        names.try_reserve(entries.len()).map_err(io::Error::other)?;
        for entry in entries {
            let name = entry
                .into_string()
                .map_err(|_| refused("managed directory contains a non-UTF-8 name"))?;
            names
                .entry(portable_key(&name)?)
                .and_modify(|exact| *exact = None)
                .or_insert(Some(name));
        }
        Ok(ManagedChildNames(names))
    }

    pub(crate) fn has_portably_exact_child_name(
        &self,
        expected: &str,
    ) -> Result<bool, LoaderError> {
        Ok(self.exact_entry_kind(expected)?.is_some())
    }

    fn exact_entry_kind_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        expected: &str,
    ) -> Result<Option<EntryKind>, LoaderError> {
        self.revalidate_locked(transition)?;
        self.exact_kind_after_revalidation(expected)
    }

    fn exact_kind_after_revalidation(
        &self,
        expected: &str,
    ) -> Result<Option<EntryKind>, LoaderError> {
        let key = portable_key(expected)?;
        let mut exact = None;
        let mut invalid = None;
        let mut count = 0;
        let limit = MAX_MANAGED_DIRECTORY_ENTRIES + usize::from(self.inner.is_root);
        let state = self.inner.directory.visit_entries(limit, |name, kind| {
            if self.inner.is_root && name == ROOT_LEASE_NAME {
                return;
            }
            count += 1;
            if invalid.is_some() {
                return;
            }
            let Some(name) = name.to_str() else {
                invalid = Some("managed directory contains a non-UTF-8 name");
                return;
            };
            match key.matches_file_name(name) {
                Ok(false) => {}
                Ok(true) if exact.is_none() && name == expected => exact = Some(kind),
                Ok(true) => invalid = Some("managed directory contains a portable path alias"),
                Err(_) => invalid = Some("managed leaf name is not portable"),
            }
        })?;
        verify_operation_admission(&self.inner.operation_pin)?;
        if state != DirectoryListingState::Complete || count > MAX_MANAGED_DIRECTORY_ENTRIES {
            return Err(refused("managed directory exceeds its listing bound"));
        }
        if let Some(message) = invalid {
            return Err(refused(message));
        }
        Ok(exact)
    }

    pub(crate) fn inspect_regular_file(
        &self,
        name: &str,
    ) -> Result<Option<ManagedFileGuard>, LoaderError> {
        self.observe(|| {
            self.revalidate()?;
            Ok(self
                .inspect_file(name, |_, _| Ok(()))?
                .map(|(guard, ())| guard))
        })
    }

    pub(crate) fn exact_entry_kind(&self, name: &str) -> Result<Option<EntryKind>, LoaderError> {
        self.observe(|| {
            self.revalidate()?;
            self.exact_kind_after_revalidation(name)
        })
    }

    fn inspect_file<T>(
        &self,
        name: &str,
        inspect: impl FnOnce(&FileCapability, &axial_fs::FileRevision) -> Result<T, LoaderError>,
    ) -> Result<Option<(ManagedFileGuard, T)>, LoaderError> {
        verify_operation_admission(&self.inner.operation_pin)?;
        let name_leaf = leaf(name)?;
        let file = match self.inner.directory.open_file(&name_leaf) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                verify_operation_admission(&self.inner.operation_pin)?;
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let revision = file.revision()?;
        let observed = inspect(&file, &revision)?;
        let guard = self.guard_from_revision(name_leaf, file, revision);
        // The open bound the name; validating the interned capability rechecks
        // that binding, immediately or before the window returns.
        if !guard
            .identity
            .with_capability(|file| Ok(file.validate_revision(&guard.revision).is_ok()))?
        {
            return Err(refused("managed file changed during admission".to_string()));
        }
        Ok(Some((guard, observed)))
    }

    pub(crate) fn file_guard_matches(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<bool, LoaderError> {
        self.observe(|| {
            self.revalidate()?;
            self.file_guard_matches_after_revalidation(name, guard)
        })
    }

    fn file_guard_matches_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<bool, LoaderError> {
        self.revalidate_locked(transition)?;
        self.file_guard_matches_after_revalidation(name, guard)
    }

    fn file_guard_matches_after_revalidation(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<bool, LoaderError> {
        Ok(self.open_matching_file(name, guard)?.is_some())
    }

    // The caller must have just verified the operation admission.
    fn open_matching_file(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<Option<FileCapability>, LoaderError> {
        let name_leaf = leaf(name)?;
        let file = match self.inner.directory.open_file(&name_leaf) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                verify_operation_admission(&self.inner.operation_pin)?;
                tracing::debug!(stage = "file_absence", "Guarded file check refused");
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        if !guard.identity.matches(&file)? {
            tracing::debug!(stage = "file_identity", "Guarded file check refused");
            return Ok(None);
        }
        let matches = match file.validate_revision(&guard.revision) {
            Ok(()) => guard.revision.size() == guard.size,
            Err(error) => {
                if tracing::enabled!(tracing::Level::DEBUG) {
                    // Diagnostic observation only: the retained guard and refusal
                    // remain unchanged, including if this later read fails.
                    let observed = file.revision().ok();
                    let size_matches = observed
                        .as_ref()
                        .map(|revision| revision.size() == guard.size);
                    let rename_stable_metadata_matches = observed
                        .as_ref()
                        .map(|revision| guard.revision.has_same_rename_stable_metadata(revision));
                    tracing::debug!(
                        stage = "file_revision_comparison",
                        io_error_kind = ?error.kind(),
                        native_code = ?error.raw_os_error(),
                        observation_available = observed.is_some(),
                        ?size_matches,
                        ?rename_stable_metadata_matches,
                        "Guarded file check refused"
                    );
                }
                false
            }
        };
        verify_operation_admission(&self.inner.operation_pin)?;
        Ok(matches.then_some(file))
    }

    pub(crate) fn read_guarded_file_bounded(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
        max_size: u64,
    ) -> Result<Vec<u8>, LoaderError> {
        self.observe(|| {
            if guard.size > max_size || guard.size > MAX_MANAGED_READ_BYTES {
                return Err(refused(
                    "managed guarded read exceeds its admitted bound".to_string(),
                ));
            }
            if !self.file_guard_matches(name, guard)? {
                return Err(refused("managed guarded read source changed".to_string()));
            }
            let bytes = guard.identity.with_capability(|file| {
                file.validate_revision(&guard.revision)?;
                let bytes = file.read_bounded(max_size.min(guard.size))?;
                file.validate_revision(&guard.revision)?;
                Ok(bytes)
            })?;
            if bytes.len() as u64 != guard.size || !self.file_guard_matches(name, guard)? {
                return Err(refused(
                    "managed guarded read source changed during reading".to_string(),
                ));
            }
            Ok(bytes)
        })
    }

    pub(crate) fn sha1_guarded_file_bytes_with_check(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
        max_size: u64,
        check: impl FnMut() -> Result<(), LoaderError>,
    ) -> Result<[u8; 20], LoaderError> {
        self.guarded_sha1(name, guard, max_size, false, check)
    }

    fn guarded_sha1(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
        max_size: u64,
        reuse_verified: bool,
        mut check: impl FnMut() -> Result<(), LoaderError>,
    ) -> Result<[u8; 20], LoaderError> {
        self.observe(|| {
            check()?;
            if guard.size > max_size {
                return Err(refused(
                    "managed guarded hash source is invalid or exceeds its bound".to_string(),
                ));
            }
            self.revalidate()?;
            let file = self.open_matching_file(name, guard)?.ok_or_else(|| {
                refused("managed guarded hash source is invalid or exceeds its bound".to_string())
            })?;
            // Callbacks may acquire the root transition lock, whose writers also
            // acquire file-proof locks. Keep this read on its own matched capability.
            let (digest, cached) = self.inner.root.hash_revision(
                &file,
                &guard.revision,
                reuse_verified,
                &mut check,
            )?;
            check()?;
            self.revalidate()?;
            // `file` was opened at `name`, so validating it rechecks that binding.
            if !guard.identity.matches(&file)? || file.validate_revision(&guard.revision).is_err() {
                return Err(refused(
                    "managed guarded hash source changed during hashing".to_string(),
                ));
            }
            if !cached {
                self.inner
                    .root
                    .record_verified_sha1(&guard.revision, digest);
            }
            Ok(digest)
        })
    }

    pub(crate) fn sha1_guarded_file_bytes(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
        max_size: u64,
    ) -> Result<[u8; 20], LoaderError> {
        self.sha1_guarded_file_bytes_with_check(name, guard, max_size, || Ok(()))
    }

    fn sha256_guarded_file_bytes(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
        max_size: u64,
    ) -> Result<[u8; 32], LoaderError> {
        self.observe(|| {
            if guard.size > max_size || !self.file_guard_matches(name, guard)? {
                return Err(refused(
                    "managed guarded hash source is invalid or exceeds its bound".to_string(),
                ));
            }
            let digest = guard
                .identity
                .with_capability(|file| sha256_file_revision(file, &guard.revision, max_size))?;
            if !self.file_guard_matches(name, guard)? {
                return Err(refused(
                    "managed guarded hash source changed during hashing".to_string(),
                ));
            }
            Ok(digest)
        })
    }

    fn create_stage(&self, slot: Option<&LeafName>) -> Result<StagedFile, LoaderError> {
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)?;
        self.revalidate_locked(&transition)?;
        let directory = &self.inner.directory;
        let created = match slot {
            Some(name) => directory.create_stage_at(name),
            None => directory.create_stage(),
        };
        match created {
            FileCreateOutcome::Created(staged) => Ok(staged),
            FileCreateOutcome::NoEffect(error) => Err(error.into()),
            FileCreateOutcome::AppliedUnverified(obligation) => {
                root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_stage_create_cleanup,
                );
                root.settle_locked(&transition)?;
                Err(unsettled("managed stage creation remains unsettled"))
            }
        }
    }

    fn discard_stage(&self, stage: StagedFile) -> Result<(), LoaderError> {
        let root = self.inner.root.clone();
        let transition = root.transition();
        retain_stage_discard_locked(&transition, stage.discard());
        root.settle_locked(&transition)
    }

    fn discard_sealed_stage_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        stage: SealedStagedFile,
    ) -> Result<(), LoaderError> {
        retain_stage_discard_locked(transition, stage.discard());
        self.inner.root.settle_locked(transition)
    }

    fn seal_stage(
        &self,
        stage: StagedFile,
        sync: SyncMode<'_>,
    ) -> Result<SealedStagedFile, LoaderError> {
        self.finish_stage(stage.seal_with_sync(sync))
    }

    fn finish_stage<T>(
        &self,
        result: Result<T, axial_fs::StageSealFailure>,
    ) -> Result<T, LoaderError> {
        match result {
            Ok(file) => Ok(file),
            Err(failure) => {
                let error = io::Error::new(failure.error().kind(), failure.error().to_string());
                self.discard_stage(failure.into_staged())?;
                Err(error.into())
            }
        }
    }

    fn guard_from_file(
        &self,
        name: LeafName,
        file: FileCapability,
    ) -> Result<ManagedFileGuard, LoaderError> {
        let revision = file.revision()?;
        Ok(self.guard_from_revision(name, file, revision))
    }

    fn guard_from_revision(
        &self,
        name: LeafName,
        file: FileCapability,
        revision: axial_fs::FileRevision,
    ) -> ManagedFileGuard {
        let size = revision.size();
        let identity = self
            .inner
            .root
            .intern_file(file, self.inner.operation_pin.clone());
        ManagedFileGuard {
            directory: self.inner.directory.clone(),
            name,
            identity,
            revision,
            size,
            _operation_pin: self.inner.operation_pin.clone(),
        }
    }

    fn promote_create_new(
        &self,
        name: LeafName,
        sealed: SealedStagedFile,
    ) -> Result<ManagedFileGuard, ManagedCreateOnlyWriteFailure> {
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)
            .map_err(|_| ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None })?;
        let directory = &self.inner.directory;
        match sealed.promote_no_replace(directory, directory, &name) {
            FilePromotionOutcome::Applied(file) => self.guard_from_file(name, file).map_err(|_| {
                ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None }
            }),
            FilePromotionOutcome::NoEffect {
                error,
                item: staged,
            } => {
                log_refusal("create", "none", &error);
                if self
                    .discard_sealed_stage_locked(&transition, staged)
                    .is_err()
                {
                    return Err(ManagedCreateOnlyWriteFailure::PromotionAttempted {
                        final_guard: None,
                    });
                }
                Err(ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None })
            }
            FilePromotionOutcome::AppliedUnverified(obligation) => {
                log_refusal("create", "unverified", obligation.error());
                let receipt = root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_file_promotion,
                );
                let _settlement = root.effects.settle();
                match receipt.claim() {
                    FilePromotionReceiptOutcome::Applied(file) => {
                        let guard = self.guard_from_file(name, file).map_err(|_| {
                            ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None }
                        })?;
                        if root.settle_locked(&transition).is_err() {
                            return Err(ManagedCreateOnlyWriteFailure::PromotionAttempted {
                                final_guard: Some(guard),
                            });
                        }
                        Ok(guard)
                    }
                    FilePromotionReceiptOutcome::NoEffect(staged) => {
                        if self
                            .discard_sealed_stage_locked(&transition, staged)
                            .is_err()
                        {
                            return Err(ManagedCreateOnlyWriteFailure::PromotionAttempted {
                                final_guard: None,
                            });
                        }
                        Err(ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None })
                    }
                    FilePromotionReceiptOutcome::Pending(receipt) => {
                        root.retain_continuation_locked(
                            &transition,
                            ManagedEffectContinuation::FilePromotion(receipt),
                        );
                        Err(ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard: None })
                    }
                }
            }
        }
    }

    pub(crate) fn write_new_exact_retained(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<ManagedFileGuard, ManagedCreateOnlyWriteFailure> {
        let name_leaf = leaf(name).map_err(ManagedCreateOnlyWriteFailure::BeforePromotion)?;
        let size = u64::try_from(bytes.len()).map_err(|_| {
            ManagedCreateOnlyWriteFailure::BeforePromotion(refused(
                "managed create-only write size overflowed".to_string(),
            ))
        })?;
        if size > MAX_MANAGED_READ_BYTES {
            return Err(ManagedCreateOnlyWriteFailure::BeforePromotion(refused(
                "managed create-only write exceeds its bound".to_string(),
            )));
        }
        let mut staged = self
            .create_stage(None)
            .map_err(ManagedCreateOnlyWriteFailure::BeforePromotion)?;
        if let Err(error) = staged.write_all(bytes) {
            self.discard_stage(staged)
                .map_err(ManagedCreateOnlyWriteFailure::BeforePromotion)?;
            return Err(ManagedCreateOnlyWriteFailure::BeforePromotion(error.into()));
        }
        let sealed = self
            .seal_stage(staged, self.before_sync())
            .map_err(ManagedCreateOnlyWriteFailure::BeforePromotion)?;
        let guard = self.promote_create_new(name_leaf, sealed)?;
        let verified = self
            .read_guarded_file_bounded(name, &guard, size)
            .is_ok_and(|written| written == bytes);
        // Promotion already synced this parent. Recheck admission after the readback.
        if self.revalidate().is_err() || !verified {
            return Err(ManagedCreateOnlyWriteFailure::PromotionAttempted {
                final_guard: Some(guard),
            });
        }
        Ok(guard)
    }

    pub(crate) fn write_new_exact_guarded(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<ManagedFileGuard, LoaderError> {
        match self.write_new_exact_retained(name, bytes) {
            Ok(guard) => Ok(guard),
            Err(ManagedCreateOnlyWriteFailure::BeforePromotion(error)) => Err(error),
            Err(ManagedCreateOnlyWriteFailure::PromotionAttempted { .. }) => Err(unsettled(
                "managed create-only publication could not be classified",
            )),
        }
    }

    pub(crate) fn write_new_exact(&self, name: &str, bytes: &[u8]) -> Result<(), LoaderError> {
        self.write_new_exact_guarded(name, bytes).map(drop)
    }

    pub(crate) fn rename_guarded_file_no_replace(
        &self,
        name: &str,
        guard: &mut ManagedFileGuard,
        destination: &ManagedDir,
        destination_name: &str,
    ) -> Result<(), ManagedGuardedFileMoveFailure> {
        self.rename_guarded_file(name, guard, destination, destination_name, None)
    }

    /// An applied move becomes durable once `syncs` is synced.
    pub(crate) fn rename_guarded_file_no_replace_deferring_sync(
        &self,
        name: &str,
        guard: &mut ManagedFileGuard,
        destination: &ManagedDir,
        destination_name: &str,
        syncs: &mut ManagedDeferredDirectorySyncs,
    ) -> Result<(), ManagedGuardedFileMoveFailure> {
        self.rename_guarded_file(name, guard, destination, destination_name, Some(syncs))
    }

    fn rename_guarded_file(
        &self,
        name: &str,
        guard: &mut ManagedFileGuard,
        destination: &ManagedDir,
        destination_name: &str,
        mut deferred: Option<&mut ManagedDeferredDirectorySyncs>,
    ) -> Result<(), ManagedGuardedFileMoveFailure> {
        let source_name = leaf(name).map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?;
        let destination_name =
            leaf(destination_name).map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?;
        if !Arc::ptr_eq(&self.inner.root, &destination.inner.root) {
            return Err(ManagedGuardedFileMoveFailure::NoEffect);
        }
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)
            .map_err(|_| ManagedGuardedFileMoveFailure::Indeterminate)?;
        self.revalidate_locked(&transition)
            .map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?;
        destination
            .revalidate_locked(&transition)
            .map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?;
        let file = self
            .inner
            .directory
            .open_file(&source_name)
            .map_err(LoaderError::from)
            .map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?;
        if !guard
            .identity
            .matches(&file)
            .map_err(LoaderError::from)
            .map_err(|_| ManagedGuardedFileMoveFailure::NoEffect)?
            || file.validate_revision(&guard.revision).is_err()
        {
            return Err(ManagedGuardedFileMoveFailure::NoEffect);
        }
        let outcome = if deferred.is_some() {
            file.move_no_replace_deferring_parent_sync(
                &destination.inner.directory,
                &destination_name,
            )
        } else {
            file.move_no_replace(&destination.inner.directory, &destination_name)
        };
        match outcome {
            FileMoveOutcome::Applied(file) => {
                if let Some(syncs) = deferred.as_deref_mut() {
                    syncs.record(self);
                    syncs.record(destination);
                }
                refresh_moved_file_guard(guard, destination, destination_name.clone(), file)
                    .map_err(|()| ManagedGuardedFileMoveFailure::AppliedUnsettled)?;
            }
            FileMoveOutcome::NoEffect { error, item: file } => {
                drop(error);
                guard.identity.replace_capability(file);
                return Err(ManagedGuardedFileMoveFailure::NoEffect);
            }
            FileMoveOutcome::AppliedUnverified(obligation) => {
                guard.identity.mark_unsettled();
                let receipt = root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_file_move,
                );
                let _settlement = root.effects.settle();
                match receipt.claim() {
                    FileMoveReceiptOutcome::Applied(file) => {
                        refresh_moved_file_guard(
                            guard,
                            destination,
                            destination_name.clone(),
                            file,
                        )
                        .map_err(|()| ManagedGuardedFileMoveFailure::AppliedUnsettled)?;
                        root.settle_locked(&transition)
                            .map_err(|_| ManagedGuardedFileMoveFailure::Indeterminate)?;
                    }
                    FileMoveReceiptOutcome::NoEffect(file) => {
                        guard.identity.replace_capability(file);
                        root.settle_locked(&transition)
                            .map_err(|_| ManagedGuardedFileMoveFailure::Indeterminate)?;
                        return Err(ManagedGuardedFileMoveFailure::NoEffect);
                    }
                    FileMoveReceiptOutcome::Pending(receipt) => {
                        root.retain_continuation_locked(
                            &transition,
                            ManagedEffectContinuation::FileMove {
                                receipt,
                                identity: guard.identity.pinless_proof(),
                            },
                        );
                        return Err(ManagedGuardedFileMoveFailure::Indeterminate);
                    }
                }
            }
        }
        let destination_name = destination_name
            .as_os_str()
            .to_str()
            .ok_or(ManagedGuardedFileMoveFailure::AppliedUnsettled)?;
        match destination.file_guard_matches_locked(&transition, destination_name, guard) {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                return Err(ManagedGuardedFileMoveFailure::AppliedUnsettled);
            }
        }
        self.revalidate_locked(&transition)
            .map_err(|_| ManagedGuardedFileMoveFailure::AppliedUnsettled)?;
        destination
            .revalidate_locked(&transition)
            .map_err(|_| ManagedGuardedFileMoveFailure::AppliedUnsettled)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn reproject_guard_at(
        &self,
        name: &str,
        guard: &mut ManagedFileGuard,
    ) -> Result<bool, LoaderError> {
        self.settle()?;
        let Some(candidate) = self.inspect_regular_file(name)? else {
            return Ok(false);
        };
        if candidate.identity != guard.identity {
            return Ok(false);
        }
        *guard = candidate;
        Ok(true)
    }

    /// Both parents are synced by the filesystem owner before it returns an applied move.
    pub(crate) fn move_child_guarded_no_replace(
        &self,
        name: &str,
        child: ManagedDir,
        destination: &ManagedDir,
        destination_name: &str,
    ) -> Result<ManagedDir, ManagedDirectoryMoveFailure> {
        self.move_child_with_sync(name, child, destination, destination_name, SyncMode::Full)
    }

    pub(crate) fn move_child_with_sync(
        &self,
        name: &str,
        child: ManagedDir,
        destination: &ManagedDir,
        destination_name: &str,
        sync: SyncMode<'_>,
    ) -> Result<ManagedDir, ManagedDirectoryMoveFailure> {
        let source_name = leaf(name).map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        let destination_leaf =
            leaf(destination_name).map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        if !Arc::ptr_eq(&self.inner.root, &destination.inner.root) {
            return Err(ManagedDirectoryMoveFailure::BeforeMove);
        }
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)
            .map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        self.revalidate_locked(&transition)
            .map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        destination
            .revalidate_locked(&transition)
            .map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        child
            .revalidate_locked(&transition)
            .map_err(|_| ManagedDirectoryMoveFailure::BeforeMove)?;
        if !Arc::ptr_eq(&self.inner.root, &destination.inner.root)
            || child.inner.path != self.inner.path.join(source_name.as_os_str())
            || child.inner.is_root
        {
            return Err(ManagedDirectoryMoveFailure::BeforeMove);
        }
        match child.inner.directory.clone().move_no_replace_with_sync(
            &destination.inner.directory,
            &destination_leaf,
            sync,
        ) {
            DirectoryMoveOutcome::Applied(directory) => destination
                .child_from_directory_locked(&transition, destination_name, directory)
                .map_err(|_| ManagedDirectoryMoveFailure::MoveAttempted),
            DirectoryMoveOutcome::NoEffect { error, item: _ } => {
                log_refusal("move_directory", "none", &error);
                Err(ManagedDirectoryMoveFailure::MoveAttempted)
            }
            DirectoryMoveOutcome::AppliedUnverified(obligation) => {
                log_refusal("move_directory", "unverified", obligation.error());
                let receipt = root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_directory_move,
                );
                let _settlement = root.effects.settle();
                match receipt.claim() {
                    DirectoryMoveReceiptOutcome::Applied(directory) => {
                        root.settle_locked(&transition)
                            .map_err(|_| ManagedDirectoryMoveFailure::MoveAttempted)?;
                        let moved = destination
                            .child_from_directory_locked(&transition, destination_name, directory)
                            .map_err(|_| ManagedDirectoryMoveFailure::MoveAttempted)?;
                        Ok(moved)
                    }
                    DirectoryMoveReceiptOutcome::NoEffect(directory) => {
                        drop(directory);
                        root.settle_locked(&transition)
                            .map_err(|_| ManagedDirectoryMoveFailure::MoveAttempted)?;
                        Err(ManagedDirectoryMoveFailure::MoveAttempted)
                    }
                    DirectoryMoveReceiptOutcome::Pending(receipt) => {
                        root.retain_continuation_locked(
                            &transition,
                            ManagedEffectContinuation::DirectoryMove(receipt),
                        );
                        Err(ManagedDirectoryMoveFailure::MoveAttempted)
                    }
                }
            }
        }
    }

    pub(crate) fn remove_guarded_file(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<(), LoaderError> {
        self.remove_guarded_file_classified(name, guard)
            .map_err(|failure| match failure {
                FileRemovalFailure::NoEffect(error)
                | FileRemovalFailure::AppliedUnsettled(error)
                | FileRemovalFailure::Indeterminate(error) => error,
            })
    }

    pub(crate) fn remove_guarded_file_classified(
        &self,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<(), FileRemovalFailure> {
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)
            .map_err(FileRemovalFailure::Indeterminate)?;
        self.remove_guarded_file_locked(&transition, name, guard)
    }

    fn remove_guarded_file_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        name: &str,
        guard: &ManagedFileGuard,
    ) -> Result<(), FileRemovalFailure> {
        use FileRemovalFailure::NoEffect;
        let (file, expected) = (|| {
            self.revalidate_locked(transition)?;
            let file = self
                .open_matching_file(name, guard)?
                .ok_or_else(|| refused("managed file removal source changed".to_string()))?;
            if guard.size > MAX_MANAGED_GUARDED_REMOVAL_BYTES {
                return Err(refused(
                    "managed file removal source exceeds its bound".to_string(),
                ));
            }
            let mut reader = file.reader(MAX_MANAGED_GUARDED_REMOVAL_BYTES)?;
            let mut observed = 0_u64;
            let mut hasher = Sha256::new();
            let mut chunk = [0_u8; 64 * 1024];
            loop {
                let read = reader.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                observed = observed
                    .checked_add(read as u64)
                    .ok_or_else(|| refused("managed file removal size overflowed".to_string()))?;
                hasher.update(&chunk[..read]);
            }
            reader.finish()?;
            file.validate_revision(&guard.revision)?;
            if observed != guard.size {
                return Err(refused(
                    "managed file removal source changed size".to_string(),
                ));
            }
            let expected =
                ExpectedFileContent::new(guard.revision.retained(), hasher.finalize().into());
            Ok((file, expected))
        })()
        .map_err(NoEffect)?;
        self.remove_file_with_content_locked(transition, file, expected)
    }

    fn remove_file_with_content_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        file: FileCapability,
        expected: ExpectedFileContent,
    ) -> Result<(), FileRemovalFailure> {
        use FileRemovalFailure::{AppliedUnsettled, Indeterminate, NoEffect};
        // Removing the parked file fully syncs this same parent.
        match self
            .inner
            .directory
            .park_file_with_sync(file.park_request(expected), self.before_sync())
        {
            FileParkOutcome::Parked(parked) => {
                retain_parked_file_removal_locked(transition, parked);
                self.inner
                    .root
                    .settle_locked(transition)
                    .map_err(AppliedUnsettled)?;
            }
            FileParkOutcome::NoEffect { error, request: _ }
            | FileParkOutcome::Preserved { error, file: _ } => {
                return Err(NoEffect(error.into()));
            }
            FileParkOutcome::AppliedUnverified(obligation) => {
                self.inner.root.retain_linear_locked(
                    transition,
                    obligation,
                    EffectOwner::retain_file_park_removal,
                );
                self.inner
                    .root
                    .settle_locked(transition)
                    .map_err(Indeterminate)?;
                return Err(Indeterminate(unsettled(
                    "managed file removal remains unsettled",
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn remove_child_tree(
        &self,
        name: &str,
        child: ManagedDir,
    ) -> Result<(), LoaderError> {
        let name = leaf(name)?;
        let root = self.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)?;
        self.revalidate_locked(&transition)?;
        child.revalidate_locked(&transition)?;
        if !Arc::ptr_eq(&root, &child.inner.root)
            || child.inner.path != self.inner.path.join(name.as_os_str())
            || child.inner.is_root
        {
            return Err(refused(
                "managed tree removal target is not the admitted child".to_string(),
            ));
        }
        match child.inner.directory.clone().park() {
            DirectoryParkOutcome::Applied(parked) => match parked.remove_tree() {
                DirectoryTreeRemovalOutcome::Removed => {
                    root.settle_locked(&transition)?;
                    self.revalidate_locked(&transition)
                }
                DirectoryTreeRemovalOutcome::Retained { error, retained } => {
                    root.retain_linear_locked(
                        &transition,
                        retained,
                        EffectOwner::retain_parked_directory_tree_removal,
                    );
                    root.settle_locked(&transition)?;
                    Err(error.into())
                }
                DirectoryTreeRemovalOutcome::Indeterminate(obligation) => {
                    root.retain_linear_locked(
                        &transition,
                        obligation,
                        EffectOwner::retain_directory_tree_removal,
                    );
                    root.settle_locked(&transition)?;
                    Err(unsettled("managed tree removal remains unsettled"))
                }
            },
            DirectoryParkOutcome::NoEffect { error, item: _ } => Err(error.into()),
            DirectoryParkOutcome::AppliedUnverified(obligation) => {
                root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_directory_park_removal,
                );
                root.settle_locked(&transition)?;
                Err(unsettled("managed tree park remains unsettled"))
            }
        }
    }

    pub(super) fn settle_remove_exact_empty_child(
        &self,
        name: &str,
        known: ManagedDir,
    ) -> ManagedExactChildCleanup {
        let name_leaf = match leaf(name) {
            Ok(name) => name,
            Err(_) => return ManagedExactChildCleanup::Known(known),
        };
        let root = self.inner.root.clone();
        let expected_identity = known.inner.identity;
        let transition = root.transition();
        if root.settle_locked(&transition).is_err() || self.revalidate_locked(&transition).is_err()
        {
            return ManagedExactChildCleanup::Known(known);
        }
        let open_exact = || -> Result<Option<ManagedDir>, LoaderError> {
            let Some(directory) =
                self.open_exact_directory_locked(&transition, name, &name_leaf)?
            else {
                return Ok(None);
            };
            let identity = directory.identity()?;
            if identity != expected_identity {
                return Ok(None);
            }
            let child = Self::from_directory_inner(
                directory,
                identity,
                root.clone(),
                self.inner.operation_pin.clone(),
                self.inner.path.join(name),
                false,
            );
            child.revalidate_locked(&transition)?;
            Ok(Some(child))
        };
        let current = match open_exact() {
            Ok(Some(current)) => current,
            Ok(None) => return ManagedExactChildCleanup::Done,
            Err(_) => return ManagedExactChildCleanup::Known(known),
        };
        let _removal = self.remove_empty_child_locked(&transition, &current);
        if root.settle_locked(&transition).is_err() || self.revalidate_locked(&transition).is_err()
        {
            return ManagedExactChildCleanup::Known(known);
        }
        match open_exact() {
            Ok(None) => ManagedExactChildCleanup::Done,
            Ok(Some(current)) => ManagedExactChildCleanup::Known(current),
            Err(_) => ManagedExactChildCleanup::Known(known),
        }
    }

    fn open_exact_directory_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        name: &str,
        name_leaf: &LeafName,
    ) -> Result<Option<Directory>, LoaderError> {
        self.inner.root.require_transition(transition);
        if self.exact_entry_kind_locked(transition, name)? != Some(EntryKind::Directory) {
            return Ok(None);
        }
        match self.inner.directory.open_directory(name_leaf) {
            Ok(directory) => Ok(Some(directory)),
            Err(error) => {
                if self.exact_entry_kind_locked(transition, name)? != Some(EntryKind::Directory) {
                    Ok(None)
                } else {
                    Err(error.into())
                }
            }
        }
    }

    fn remove_empty_child_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        child: &ManagedDir,
    ) -> Result<(), LoaderError> {
        self.inner.root.require_transition(transition);
        if child.inner.path.parent() != Some(self.inner.path.as_path()) || child.inner.is_root {
            return Err(refused(
                "managed directory removal target is not a child".to_string(),
            ));
        }
        match child.inner.directory.clone().park() {
            DirectoryParkOutcome::Applied(parked) => match parked.remove_empty() {
                DirectoryRemovalOutcome::Applied(()) => Ok(()),
                DirectoryRemovalOutcome::NoEffect {
                    error,
                    item: parked,
                } => {
                    self.inner.root.retain_linear_locked(
                        transition,
                        parked,
                        EffectOwner::retain_parked_directory_removal,
                    );
                    self.inner.root.settle_locked(transition)?;
                    Err(error.into())
                }
                DirectoryRemovalOutcome::AppliedUnverified(obligation) => {
                    self.inner.root.retain_linear_locked(
                        transition,
                        obligation,
                        EffectOwner::retain_directory_removal,
                    );
                    self.inner.root.settle_locked(transition)?;
                    Err(unsettled("managed directory removal remains unsettled"))
                }
            },
            DirectoryParkOutcome::NoEffect { error, item: _ } => Err(error.into()),
            DirectoryParkOutcome::AppliedUnverified(obligation) => {
                self.inner.root.retain_linear_locked(
                    transition,
                    obligation,
                    EffectOwner::retain_directory_park_removal,
                );
                self.inner.root.settle_locked(transition)?;
                Err(unsettled("managed directory park remains unsettled"))
            }
        }
    }

    fn retain_child_tree_removal_locked(
        &self,
        transition: &ManagedEffectTransition<'_>,
        child: &ManagedDir,
    ) -> Result<(), LoaderError> {
        self.inner.root.require_transition(transition);
        if !Arc::ptr_eq(&self.inner.root, &child.inner.root)
            || child.inner.path.parent() != Some(self.inner.path.as_path())
            || child.inner.is_root
        {
            return Err(refused(
                "managed tree removal target is not an admitted child".to_string(),
            ));
        }
        match child.inner.directory.clone().park() {
            DirectoryParkOutcome::Applied(parked) => match parked.remove_tree() {
                DirectoryTreeRemovalOutcome::Removed => Ok(()),
                DirectoryTreeRemovalOutcome::Retained { retained, .. } => {
                    self.inner.root.retain_linear_locked(
                        transition,
                        retained,
                        EffectOwner::retain_parked_directory_tree_removal,
                    );
                    Ok(())
                }
                DirectoryTreeRemovalOutcome::Indeterminate(obligation) => {
                    self.inner.root.retain_linear_locked(
                        transition,
                        obligation,
                        EffectOwner::retain_directory_tree_removal,
                    );
                    Ok(())
                }
            },
            DirectoryParkOutcome::NoEffect { error, item: _ } => Err(error.into()),
            DirectoryParkOutcome::AppliedUnverified(obligation) => {
                self.inner.root.retain_linear_locked(
                    transition,
                    obligation,
                    EffectOwner::retain_directory_park_removal,
                );
                Ok(())
            }
        }
    }
}

impl ManagedDir {}

fn sha256_file_revision(
    file: &FileCapability,
    revision: &axial_fs::FileRevision,
    max_size: u64,
) -> Result<[u8; 32], LoaderError> {
    if revision.size() > max_size {
        return Err(refused("managed file hash exceeds its bound".to_string()));
    }
    file.validate_revision(revision)?;
    let mut reader = file.reader(max_size)?;
    let mut observed = 0_u64;
    let mut hasher = Sha256::new();
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        observed = observed
            .checked_add(read as u64)
            .ok_or_else(|| refused("managed file hash size overflowed".to_string()))?;
        hasher.update(&chunk[..read]);
    }
    reader.finish()?;
    file.validate_revision(revision)?;
    if observed != revision.size() {
        return Err(refused(
            "managed file changed size during hashing".to_string(),
        ));
    }
    Ok(hasher.finalize().into())
}

/// Callers learn what a refused operation left behind. Only the log keeps the reason of
/// the system, without its text, which can name private folders.
fn log_refusal(operation: &'static str, effect: &'static str, error: &io::Error) {
    tracing::warn!(
        operation,
        effect,
        kind = ?error.kind(),
        raw_os_error = error.raw_os_error(),
        "A file operation was refused."
    );
}

fn unsettled(message: &'static str) -> LoaderError {
    LoaderError::Io(io::Error::new(io::ErrorKind::WouldBlock, message))
}

#[cfg(any(test, feature = "test-support"))]
fn absolute_root_key(path: &Path) -> Result<PathBuf, LoaderError> {
    use std::path::Component;

    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(refused(
                        "managed root escapes its absolute namespace".to_string(),
                    ));
                }
            }
        }
    }
    Ok(normalized)
}

#[cfg(any(test, feature = "test-support"))]
fn acquire_root_session(path: &Path) -> Result<RootSession, LoaderError> {
    settle_root_session_acquisition(RootSession::acquire(path))
}

#[cfg(any(test, feature = "test-support"))]
fn settle_root_session_acquisition(
    mut outcome: axial_fs::RootSessionAcquireOutcome,
) -> Result<RootSession, LoaderError> {
    for _ in 0..3 {
        outcome = match outcome {
            axial_fs::RootSessionAcquireOutcome::Acquired(session) => return Ok(session),
            axial_fs::RootSessionAcquireOutcome::NoEffect(error) => {
                return Err(refused(error.to_string()));
            }
            axial_fs::RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
                obligation.reconcile()
            }
        };
    }
    match outcome {
        axial_fs::RootSessionAcquireOutcome::Acquired(session) => Ok(session),
        axial_fs::RootSessionAcquireOutcome::NoEffect(error) => Err(refused(error.to_string())),
        axial_fs::RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
            let error = obligation.error().to_string();
            if let Err(obligation) = obligation.cleanup()
                && obligation.acknowledge_preserved().is_err()
            {
                std::process::abort();
            }
            Err(refused(error))
        }
    }
}

impl ManagedLibraryRoot {
    /// Wrap an already admitted root without acquiring a second physical lease.
    /// The lifecycle owner must retain this root and attach its generation pin
    /// to every operation through `try_acquire_retaining`.
    pub fn from_directory(directory: Directory) -> io::Result<Self> {
        let effects = directory.create_effect_owner()?;
        let root = ManagedDir::from_directory(directory, effects).map_err(loader_io)?;
        root.settle().map_err(loader_io)?;
        let admission = ManagedLibraryAdmission::Root(Arc::clone(&root.inner.root));
        Self::finish_construction(root, admission)
    }

    pub fn try_acquire_retaining(
        &self,
        retained: Arc<dyn Send + Sync>,
    ) -> io::Result<ManagedLibraryOperation> {
        let mut operation = self.try_acquire()?;
        Arc::get_mut(&mut operation.pin)
            .expect("newly acquired operation pin is exclusive")
            ._retained = Some(retained);
        Ok(operation)
    }

    fn finish_construction(
        root: ManagedDir,
        admission: ManagedLibraryAdmission,
    ) -> io::Result<Self> {
        let admission = Arc::new(ManagedLibraryAdmissionVerifier {
            current: admission,
            root_identity: root.inner.identity.filesystem_identity(),
        });
        let managed = Self {
            authority: Arc::new(ManagedLibraryAuthority {
                root,
                admission,
                lifecycle: ManagedAuthorityLifecycle::new(),
                published: Arc::default(),
            }),
        };
        managed.revalidate()?;
        Ok(managed)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn open_for_test(path: &Path) -> io::Result<Self> {
        let configured_path = absolute_root_key(path).map_err(loader_io)?;
        let session = acquire_root_session(&configured_path).map_err(loader_io)?;
        let directory = session.root()?;
        let admission = session.admit_absolute_directory(&configured_path)?;
        if admission.identity()? != directory.identity()? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "managed test admission does not match the leased root",
            ));
        }
        let effects = directory.create_effect_owner()?;
        let root = ManagedDir::from_directory_with_session_and_path(
            directory,
            effects,
            Some(session),
            configured_path,
        )
        .map_err(loader_io)?;
        root.settle().map_err(loader_io)?;
        Self::finish_construction(root, ManagedLibraryAdmission::Retained(admission))
    }

    pub fn try_acquire(&self) -> io::Result<ManagedLibraryOperation> {
        self.authority.try_acquire()
    }

    pub fn witness(&self) -> ManagedLibraryWitness {
        ManagedLibraryWitness {
            authority: Arc::downgrade(&self.authority),
            retained: None,
        }
    }

    pub fn settle(&self) -> io::Result<()> {
        self.authority.root.settle().map_err(loader_io)
    }

    /// The application lifecycle uses the retained create/settlement protocol
    /// for its fixed runtime cache, independently from selected library work.
    pub fn prepare_runtime_directory(&self) -> io::Result<Directory> {
        self.revalidate()?;
        let runtime = self
            .authority
            .root
            .open_or_create_child("runtime")
            .map_err(loader_io)?;
        self.revalidate()?;
        Ok(runtime.inner.directory.clone())
    }

    pub fn revalidate(&self) -> io::Result<()> {
        self.authority.revalidate()
    }

    pub fn binding(&self) -> io::Result<ManagedLibraryBinding> {
        self.revalidate()?;
        self.authority.admission_binding()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ManagedLibraryTestAuthority {
    pub fn open(path: &Path) -> io::Result<Self> {
        let root = ManagedLibraryRoot::open_for_test(path)?;
        let operation = root.try_acquire()?;
        Ok(Self {
            operation,
            _root: root,
        })
    }

    pub fn operation(&self) -> &ManagedLibraryOperation {
        &self.operation
    }
}

#[cfg(any(test, feature = "test-support"))]
impl std::ops::Deref for ManagedLibraryTestAuthority {
    type Target = ManagedLibraryOperation;

    fn deref(&self) -> &Self::Target {
        self.operation()
    }
}

impl ManagedLibraryAuthority {
    fn close(&self) {
        self.lifecycle.close();
    }

    fn try_acquire(self: &Arc<Self>) -> io::Result<ManagedLibraryOperation> {
        self.revalidate()?;
        let operation = ManagedLibraryOperation {
            authority: Arc::clone(self),
            pin: self.acquire_open_pin()?,
        };
        operation.revalidate()?;
        Ok(operation)
    }

    fn acquire_open_pin(&self) -> io::Result<Arc<ManagedOperationPin>> {
        self.lifecycle
            .acquire_pin(Some(Arc::clone(&self.admission)))
    }

    fn revalidate(&self) -> io::Result<()> {
        self.admission.verify()?;
        match &self.admission.current {
            ManagedLibraryAdmission::Root(root) => root.require_settled().map_err(loader_io)?,
            #[cfg(any(test, feature = "test-support"))]
            ManagedLibraryAdmission::Retained(_) => self.root.revalidate().map_err(loader_io)?,
        }
        self.admission.verify()
    }

    fn admission_binding(&self) -> io::Result<ManagedLibraryBinding> {
        self.admission.binding().map(ManagedLibraryBinding)
    }
}

impl ManagedLibraryAdmissionVerifier {
    fn verify(&self) -> io::Result<()> {
        self.current.revalidate(self.root_identity)
    }

    fn binding(&self) -> io::Result<axial_fs::DirectoryFilesystemIdentity> {
        self.current.filesystem_identity()
    }
}

impl ManagedLibraryWitness {
    pub fn try_acquire(&self) -> io::Result<ManagedLibraryOperation> {
        let mut operation = self
            .authority
            .upgrade()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "managed library expired"))?
            .try_acquire()?;
        Arc::get_mut(&mut operation.pin)
            .expect("new operation pin is exclusive")
            ._retained = self.retained.clone();
        Ok(operation)
    }
}

impl ManagedLibraryOperation {
    pub fn available_bytes(&self) -> Option<u64> {
        self.authority.root.available_bytes()
    }

    /// Runs read-only library observations sharing one validation window for
    /// the library root and its current admission. Every relied-on directory,
    /// root and lease is validated again before the result is returned; a
    /// failed closing validation refuses the result.
    pub fn observe_validated<T>(&self, observe: impl FnOnce() -> T) -> io::Result<T> {
        let library = || {
            self.authority
                .root
                .inner
                .directory
                .observe_validated(observe)
        };
        match &self.authority.admission.current {
            ManagedLibraryAdmission::Root(root) => root.anchor.observe_validated(library)?,
            #[cfg(any(test, feature = "test-support"))]
            ManagedLibraryAdmission::Retained(directory) => directory.observe_validated(library)?,
        }
    }

    /// Reuse one unchanged parent chain while observing related files. The
    /// cursor owns no file descriptors beyond that chain and each returned file.
    pub fn file_batch(&self) -> ManagedLibraryFileBatch {
        ManagedLibraryFileBatch {
            operation: self.clone(),
            parent: None,
            object_shards: None,
        }
    }

    /// Native directories an earlier run of this application published under
    /// `cache/natives` and left behind. Each becomes an exact cleanup receipt
    /// only when `listed` accepts its manifest bytes and the directory holds
    /// exactly the files that manifest lists, each with the listed size and
    /// SHA-1, plus the manifest. Any other entry is left untouched. At most
    /// `limit` directories are examined, with aggregate limits of 16 MiB of
    /// manifests, 4096 retained file guards and 512 MiB of payload verification.
    /// Entries beyond those budgets stay untouched. Blocking capability I/O.
    pub fn recover_native_directories(
        &self,
        limit: usize,
        listed: impl Fn(&[u8]) -> Option<Vec<(String, u64, [u8; 20])>>,
    ) -> io::Result<Vec<ManagedNativeDirectory>> {
        const MANIFEST: &str = ".axial-native-manifest.json";
        const MAX_MANIFEST_BYTES: u64 = 4 << 20;
        const MAX_BATCH_MANIFEST_BYTES: u64 = 16 << 20;
        const MAX_BATCH_FILES: usize = 4096;
        const MAX_BATCH_PAYLOAD_BYTES: u64 = 512 << 20;
        self.revalidate()?;
        let managed = self.managed_directory().map_err(loader_io)?;
        let Some(natives) = managed
            .open_child_if_exists("cache")
            .map_err(loader_io)?
            .map(|cache| cache.open_child_if_exists("natives"))
            .transpose()
            .map_err(loader_io)?
            .flatten()
        else {
            return Ok(Vec::new());
        };
        let mut recovered = Vec::new();
        let mut manifest_bytes = 0_u64;
        let mut file_count = 0_usize;
        let mut payload_bytes = 0_u64;
        for name in natives.entries_bounded(limit).map_err(loader_io)? {
            let Some(name) = name.to_str().map(str::to_owned) else {
                continue;
            };
            let generated = name.strip_prefix("native-").is_some_and(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            });
            if !generated {
                continue;
            }
            let proven = (|| -> Result<Option<ManagedNativeDirectory>, LoaderError> {
                let Some(directory) = natives.open_child_if_exists(&name)? else {
                    return Ok(None);
                };
                let Some(manifest_guard) = directory.inspect_regular_file(MANIFEST)? else {
                    return Ok(None);
                };
                if manifest_guard.size > MAX_MANIFEST_BYTES {
                    return Ok(None);
                }
                let Some(total) = manifest_bytes.checked_add(manifest_guard.size) else {
                    return Ok(None);
                };
                if total > MAX_BATCH_MANIFEST_BYTES {
                    return Ok(None);
                }
                manifest_bytes = total;
                let manifest = directory.read_guarded_file_bounded(
                    MANIFEST,
                    &manifest_guard,
                    MAX_MANIFEST_BYTES,
                )?;
                let Some(files) = listed(&manifest).filter(|files| files.len() < 4096) else {
                    return Ok(None);
                };
                let Some(count) = file_count.checked_add(files.len() + 1) else {
                    return Ok(None);
                };
                if count > MAX_BATCH_FILES {
                    return Ok(None);
                }
                file_count = count;
                let manifest_name = PortableFileName::new_exact(MANIFEST)
                    .map_err(|_| refused("native manifest name"))?;
                let mut names = std::collections::HashSet::from([manifest_name.key()]);
                let mut portable_files = Vec::with_capacity(files.len());
                let mut bytes = manifest_guard.size;
                for (file, size, _) in &files {
                    let Ok(portable) = PortableFileName::new_exact(file) else {
                        return Ok(None);
                    };
                    if !names.insert(portable.key()) || *size > (128 << 20) {
                        return Ok(None);
                    }
                    let Some(total) = bytes.checked_add(*size) else {
                        return Ok(None);
                    };
                    bytes = total;
                    portable_files.push(portable);
                }
                let Some(total) = payload_bytes.checked_add(bytes) else {
                    return Ok(None);
                };
                if total > MAX_BATCH_PAYLOAD_BYTES {
                    return Ok(None);
                }
                payload_bytes = total;
                let entries = directory.entries_bounded(files.len() + 1)?;
                if entries.len() != files.len() + 1 {
                    return Ok(None);
                }
                let mut guards = Vec::with_capacity(entries.len());
                for ((file, size, sha1), portable) in files.iter().zip(portable_files) {
                    let Some(guard) = directory.inspect_regular_file(file)? else {
                        return Ok(None);
                    };
                    if guard.size != *size
                        || directory.sha1_guarded_file_bytes(file, &guard, *size)? != *sha1
                    {
                        return Ok(None);
                    }
                    guards.push((
                        portable,
                        NativeFile {
                            guard,
                            sha256: None,
                        },
                    ));
                }
                guards.push((
                    manifest_name,
                    NativeFile {
                        guard: manifest_guard,
                        sha256: None,
                    },
                ));
                let relative = PortableRelativePath::new_exact(&format!("cache/natives/{name}"))
                    .map_err(|_| refused("native directory name"))?;
                let receipt = ManagedNativeDirectory {
                    operation: self.clone(),
                    relative,
                    cleanup: Mutex::new(ManagedNativeCleanup {
                        parent: natives.clone(),
                        name: name.clone(),
                        directory,
                        guards,
                        started: false,
                        complete: false,
                    }),
                };
                // Exactly the listed files and the manifest, still unchanged.
                Ok(receipt.revalidate().is_ok().then_some(receipt))
            })();
            // A directory that cannot be proven is left exactly as found.
            if let Ok(Some(receipt)) = proven {
                recovered.push(receipt);
            }
        }
        Ok(recovered)
    }

    /// Publish a fresh native extraction owned by this generation. Every
    /// post-creation failure returns its exact partial cleanup receipt.
    pub fn publish_native_directory(
        &self,
        mut files: Vec<(PortableFileName, Vec<u8>)>,
    ) -> Result<ManagedNativeDirectory, ManagedNativePublicationFailure> {
        const MANIFEST: &str = ".axial-native-manifest.json";
        if files.is_empty() || files.len() > 4096 {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "invalid native file count").into(),
            );
        }
        let mut names = std::collections::HashSet::new();
        let mut total = 0_u64;
        let mut manifest_count = 0;
        for (name, bytes) in &files {
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| io::Error::other("native payload size overflow"))?;
            if !names.insert(name.key()) || bytes.len() > (128 << 20) || total > (512 << 20) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native payload exceeds bounds or repeats a name",
                )
                .into());
            }
            manifest_count += usize::from(name.as_str() == MANIFEST);
        }
        if manifest_count != 1 {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "native manifest is required").into(),
            );
        }
        files.sort_by(|(left, _), (right, _)| {
            (left.as_str() == MANIFEST, left.as_str())
                .cmp(&(right.as_str() == MANIFEST, right.as_str()))
        });
        self.revalidate()?;
        let parent = self
            .managed_directory()
            .map_err(loader_io)?
            .open_or_create_child("cache")
            .map_err(loader_io)?
            .open_or_create_child("natives")
            .map_err(loader_io)?;
        let name = format!("native-{}", uuid::Uuid::new_v4().simple());
        let relative = PortableRelativePath::new_exact(&format!("cache/natives/{name}"))
            .map_err(|_| io::Error::other("generated native path is invalid"))?;
        let directory = parent.create_child_new(&name).map_err(loader_io)?;
        let mut receipt = ManagedNativeDirectory {
            operation: self.clone(),
            relative,
            cleanup: Mutex::new(ManagedNativeCleanup {
                parent,
                name,
                directory,
                guards: Vec::with_capacity(files.len()),
                started: false,
                complete: false,
            }),
        };
        // The fresh directory already has an owner. A failed closing check
        // returns that same receipt with every promoted guard still attached.
        let publication = self
            .authority
            .root
            .batch_validated(|| receipt.publish(files), loader_io)
            .and_then(|()| receipt.revalidate());
        if let Err(error) = publication {
            return Err(ManagedNativePublicationFailure {
                error,
                receipt: Some(receipt),
            });
        }
        Ok(receipt)
    }

    /// Publishes content under its own digest and reads it back. An interrupted
    /// attempt can only leave identical content for a later one.
    pub fn publish_compiled(
        &self,
        bytes: &[u8],
        extension: &str,
    ) -> io::Result<([u8; 32], ManagedLibraryFile)> {
        const MAX_BYTES: usize = 96 << 20;
        let directory = self
            .managed_directory()
            .and_then(|root| root.open_or_create_child("compiled"))
            .map_err(loader_io)?;
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err(io::Error::other("invalid compilation size"));
        }
        let expected: [u8; 32] = Sha256::digest(bytes).into();
        let name = format!("{}.{extension}", hex::encode(expected));
        let guard = if let Some(guard) = directory.inspect_regular_file(&name).map_err(loader_io)? {
            let digest = directory
                .sha256_guarded_file_bytes(&name, &guard, bytes.len() as u64)
                .map_err(loader_io)?;
            if guard.size != bytes.len() as u64 || digest != expected {
                return Err(io::Error::other("compiled content changed"));
            }
            guard
        } else {
            directory
                .write_new_exact_guarded(&name, bytes)
                .map_err(loader_io)?
        };
        Ok((
            expected,
            ManagedLibraryFile {
                operation: self.clone(),
                directory,
                name,
                guard,
            },
        ))
    }

    /// Capture a regular file from this admitted generation without accepting an absolute path.
    pub fn observe_file(
        &self,
        relative: &PortableRelativePath,
    ) -> io::Result<Option<ManagedLibraryFile>> {
        self.revalidate()?;
        let mut directory = self.managed_directory().map_err(loader_io)?;
        let mut segments = relative.as_str().split('/').peekable();
        while let Some(segment) = segments.next() {
            if segments.peek().is_none() {
                return directory
                    .inspect_regular_file(segment)
                    .map(|guard| {
                        guard.map(|guard| ManagedLibraryFile {
                            operation: self.clone(),
                            directory,
                            name: segment.to_string(),
                            guard,
                        })
                    })
                    .map_err(loader_io);
            }
            directory = match directory.open_child_if_exists(segment).map_err(loader_io)? {
                Some(directory) => directory,
                None => return Ok(None),
            };
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path is empty",
        ))
    }

    pub fn witness(&self) -> ManagedLibraryWitness {
        ManagedLibraryWitness {
            authority: Arc::downgrade(&self.authority),
            retained: self.pin._retained.clone(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prepare_layout(&self) -> io::Result<()> {
        let root = self.managed_directory().map_err(loader_io)?;
        for name in ["versions", "libraries", "assets"] {
            root.open_or_create_child(name).map_err(loader_io)?;
        }
        root.open_or_create_child("cache")
            .and_then(|cache| cache.open_or_create_child("loaders"))
            .and_then(|loaders| loaders.open_or_create_child("catalog"))
            .map_err(loader_io)?;
        root.sync().map_err(loader_io)?;
        self.revalidate()
    }

    pub fn revalidate(&self) -> io::Result<()> {
        self.authority.revalidate()
    }

    pub fn validate_read_projection(&self, path: &Path) -> io::Result<()> {
        self.revalidate()?;
        self.authority
            .root
            .inner
            .directory
            .validate_absolute_projection(path)?;
        self.revalidate()?;
        Ok(())
    }

    pub(crate) fn managed_directory(&self) -> Result<ManagedDir, LoaderError> {
        self.revalidate().map_err(LoaderError::Io)?;
        let directory = self
            .authority
            .root
            .with_operation_pin(Arc::clone(&self.pin));
        directory.revalidate()?;
        Ok(directory)
    }
}

/// A pinned, immutable observation of a single file in an admitted library generation.
/// It grants bounded read authority only; it does not grant publication or deletion authority.
pub struct ManagedLibraryFile {
    operation: ManagedLibraryOperation,
    directory: ManagedDir,
    name: String,
    guard: ManagedFileGuard,
}

/// A per-call observation cursor, not a readiness cache. Only the most recent
/// parent chain is retained; portable path bounds limit its depth independently
/// of the number of files. Namespace drift refreshes its exact-name proofs
/// without replacing retained directory authority.
pub struct ManagedLibraryFileBatch {
    operation: ManagedLibraryOperation,
    parent: Option<FileBatchParent>,
    object_shards: Option<(DirectoryRevision, ManagedChildNames)>,
}

struct FileBatchParent {
    relative: String,
    directory: ManagedDir,
    revisions: Vec<(ManagedDir, DirectoryRevision)>,
}

enum FileCheck<'a> {
    Guard(&'a ManagedFileGuard),
    Revision(&'a axial_fs::FileRevisionObservation),
    Missing,
}

impl FileBatchParent {
    fn revalidate(&mut self) -> io::Result<()> {
        self.directory.revalidate().map_err(loader_io)?;
        self.revalidate_namespaces()
    }

    // The deepest retained capability checks managed admission and every
    // ancestor binding. Native revision reads still fence each namespace.
    fn revalidate_namespaces(&mut self) -> io::Result<()> {
        let unchanged = if let Some((anchor, _)) = self.revisions.first() {
            match anchor.inner.directory.parent_revisions_to(
                &self.directory.inner.directory,
                axial_fs::MAX_REVISION_DEPTH,
            )? {
                Some(observed) => {
                    if observed.len() != self.revisions.len() {
                        return Err(io::Error::other("managed batch ancestry changed"));
                    }
                    observed
                        .iter()
                        .zip(&self.revisions)
                        .all(|(current, (_, retained))| current == retained)
                }
                None => false,
            }
        } else {
            true
        };
        // Changed namespaces and deeper retained anchors keep the original
        // sequential refresh; an earlier sample must not bless later aliases.
        if !unchanged {
            for (index, name) in self
                .relative
                .split('/')
                .filter(|name| !name.is_empty())
                .enumerate()
            {
                let child = self
                    .revisions
                    .get(index + 1)
                    .map(|(directory, _)| directory)
                    .unwrap_or(&self.directory)
                    .clone();
                let (directory, revision) = &mut self.revisions[index];
                if directory.inner.directory.revision()? != *revision {
                    revalidate_batch_child(directory, &child, name, revision)?;
                }
            }
        }
        self.directory.revalidate().map_err(loader_io)?;
        Ok(())
    }

    fn finish_observation<'a>(
        &mut self,
        revision: &DirectoryRevision,
        checks: impl IntoIterator<Item = (&'a str, FileCheck<'a>)>,
    ) -> io::Result<()> {
        self.revalidate()?;
        for (name, check) in checks {
            match check {
                FileCheck::Guard(guard) => {
                    if !self
                        .directory
                        .file_guard_matches_after_revalidation(name, guard)
                        .map_err(loader_io)?
                    {
                        return Err(io::Error::other(
                            "managed batch file changed during observation",
                        ));
                    }
                }
                FileCheck::Revision(expected) => self
                    .directory
                    .inner
                    .directory
                    .validate_file_revision_observation(
                        &leaf(name).map_err(loader_io)?,
                        expected,
                    )?,
                FileCheck::Missing => {}
            }
        }
        // Unlike cached ancestor proofs, the leaf namespace is fenced for
        // this observation only, including absence and newly added aliases.
        self.directory.inner.directory.validate_revision(revision)?;
        self.revalidate_namespaces()
    }
}

fn revalidate_batch_child(
    directory: &ManagedDir,
    child: &ManagedDir,
    name: &str,
    revision: &mut DirectoryRevision,
) -> io::Result<()> {
    // A changed directory stamp expires the cached name proof. Recheck the
    // exact portable name while retaining the original child capability.
    for _ in 0..3 {
        child.revalidate().map_err(loader_io)?;
        // Native revision reads already validate the retained ancestor chain;
        // child revalidation supplies managed admission and settlement checks.
        let before = directory.inner.directory.revision()?;
        if before == *revision {
            return Ok(());
        }
        let observed = directory
            .open_child_if_exists(name)
            .map_err(loader_io)?
            .ok_or_else(|| io::Error::other("managed batch ancestor disappeared"))?;
        if observed.inner.identity != child.inner.identity {
            return Err(io::Error::other("managed batch ancestor changed"));
        }
        child.revalidate().map_err(loader_io)?;
        let after = directory.inner.directory.revision()?;
        if before == after {
            *revision = after;
            return Ok(());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "managed batch ancestor namespace kept changing",
    ))
}

/// A short-lived launch observation. Directory handles have weak authority:
/// retaining the ancestry does not pin a generation or grant a file lease.
pub struct ManagedInputRevision {
    path: PortableRelativePath,
    revision: axial_fs::FileRevisionObservation,
    parents: Option<(Directory, Vec<DirectoryRevision>)>,
}

impl ManagedLibraryFileBatch {
    pub fn observe_input(
        &mut self,
        path: PortableRelativePath,
        handle_budget: &mut usize,
    ) -> io::Result<(ManagedLibraryFile, ManagedInputRevision)> {
        let file = self.observe_file(&path)?.ok_or(io::ErrorKind::NotFound)?;
        let parent = self.parent.as_ref().expect("observed file parent");
        let parents = handle_budget
            .checked_sub(parent.revisions.len())
            .map(|remaining| {
                *handle_budget = remaining;
                (
                    parent.directory.inner.directory.clone(),
                    parent
                        .revisions
                        .iter()
                        .map(|(_, revision)| *revision)
                        .collect(),
                )
            });
        let revision = file.revision_observation();
        Ok((
            file,
            ManagedInputRevision {
                path,
                revision,
                parents,
            },
        ))
    }

    pub fn validate_input(&mut self, input: &ManagedInputRevision) -> io::Result<()> {
        if let Some((directory, parents)) = &input.parents {
            let root = &self.operation.authority.root.inner.directory;
            let unchanged = || {
                root.parent_revisions_to(directory, axial_fs::MAX_REVISION_DEPTH)
                    .map(|found| found.as_ref() == Some(parents))
            };
            self.operation.revalidate()?;
            if unchanged()? {
                let name = input.path.as_str().rsplit('/').next().expect("file name");
                let namespace = directory.revision()?;
                directory.validate_file_revision_observation(
                    &leaf(name).map_err(loader_io)?,
                    &input.revision,
                )?;
                directory.validate_revision(&namespace)?;
                if unchanged()? {
                    return self.operation.revalidate();
                }
            }
        }
        // Re-establish portable name checks on any changed ancestor.
        self.validate_revision(&input.path, &input.revision)
    }

    pub fn validate_revision(
        &mut self,
        relative: &PortableRelativePath,
        expected: &axial_fs::FileRevisionObservation,
    ) -> io::Result<()> {
        self.validate_revisions(std::iter::once((relative, expected)))
    }

    /// Adjacent siblings share the parent and namespace checks. Each leaf still
    /// opens against its own original revision inside the directory fence.
    pub fn validate_revisions<'a>(
        &mut self,
        files: impl Iterator<
            Item = (
                &'a PortableRelativePath,
                &'a axial_fs::FileRevisionObservation,
            ),
        >,
    ) -> io::Result<()> {
        let mut files = files
            .map(|(path, revision)| {
                let path = path.as_str();
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
                (parent, name, revision)
            })
            .peekable();
        let result = (|| {
            while let Some(&(parent_path, _, _)) = files.peek() {
                if !self.prepare_parent(parent_path)? {
                    return Err(io::Error::from(io::ErrorKind::NotFound));
                }
                let parent = self.parent.as_mut().expect("observed parent chain");
                let revision = parent.directory.inner.directory.revision()?;
                let siblings = std::iter::from_fn(|| {
                    files
                        .next_if(|(path, _, _)| *path == parent_path)
                        .map(|(_, name, expected)| (name, FileCheck::Revision(expected)))
                });
                parent.finish_observation(&revision, siblings)?;
                self.operation.revalidate()?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.parent = None;
        }
        result
    }

    pub fn observe_file(
        &mut self,
        relative: &PortableRelativePath,
    ) -> io::Result<Option<ManagedLibraryFile>> {
        self.observe_file_sha1(relative, None).map(|(file, _)| file)
    }

    /// Hash through the observation's open file only when its size matches
    /// the requested bound.
    pub fn observe_file_sha1(
        &mut self,
        relative: &PortableRelativePath,
        hash_size: Option<u64>,
    ) -> io::Result<(Option<ManagedLibraryFile>, Option<[u8; 20]>)> {
        let result = self.observe(relative, hash_size);
        if result.is_err() {
            self.parent = None;
        }
        result
    }

    fn observe(
        &mut self,
        relative: &PortableRelativePath,
        hash_size: Option<u64>,
    ) -> io::Result<(Option<ManagedLibraryFile>, Option<[u8; 20]>)> {
        let (parent_path, name) = relative
            .as_str()
            .rsplit_once('/')
            .unwrap_or(("", relative.as_str()));
        if !self.prepare_parent(parent_path)? {
            return Ok((None, None));
        }
        let parent = self.parent.as_mut().expect("observed parent chain");
        parent.revalidate()?;
        let revision = parent.directory.inner.directory.revision()?;
        let observed = parent
            .directory
            .inspect_file(name, |file, revision| {
                if hash_size != Some(revision.size()) {
                    return Ok(None);
                }
                let check = || self.operation.revalidate().map_err(LoaderError::Io);
                hash_file(file, revision, check).map(Some)
            })
            .map_err(loader_io)?;
        let check = observed
            .as_ref()
            .map_or(FileCheck::Missing, |(guard, _)| FileCheck::Guard(guard));
        parent.finish_observation(&revision, [(name, check)])?;
        self.operation.revalidate()?;
        let Some((guard, digest)) = observed else {
            return Ok((None, None));
        };
        let file = ManagedLibraryFile {
            operation: self.operation.clone(),
            directory: parent.directory.clone(),
            name: name.to_owned(),
            guard,
        };
        Ok((Some(file), digest))
    }

    /// Whether the folder exists.
    fn prepare_parent(&mut self, parent_path: &str) -> io::Result<bool> {
        if self
            .parent
            .as_ref()
            .is_some_and(|parent| parent.relative == parent_path)
        {
            self.operation.revalidate()?;
            return Ok(true);
        }
        let mut parent = match self.parent.take() {
            Some(mut parent) => {
                let shared = parent
                    .relative
                    .split('/')
                    .filter(|name| !name.is_empty())
                    .zip(parent_path.split('/').filter(|name| !name.is_empty()))
                    .take_while(|(retained, requested)| retained == requested)
                    .count();
                if shared < parent.revisions.len() {
                    parent.directory = parent.revisions[shared].0.clone();
                    parent.revisions.truncate(shared);
                }
                let prefix_bytes = parent_path
                    .split('/')
                    .take(shared)
                    .map(str::len)
                    .sum::<usize>()
                    + shared.saturating_sub(1);
                parent.relative.truncate(prefix_bytes);
                // Keep the shared capabilities, not a new binding to the same
                // names. The discarded branch need no longer exist.
                parent.revalidate()?;
                parent
            }
            None => FileBatchParent {
                relative: String::new(),
                directory: self.operation.managed_directory().map_err(loader_io)?,
                revisions: Vec::new(),
            },
        };
        let shared = parent.revisions.len();
        for segment in parent_path
            .split('/')
            .filter(|name| !name.is_empty())
            .skip(shared)
        {
            // Capture before the alias-checked listing. A later stamp must
            // never bless a namespace change during that walk.
            let mut revision = parent.directory.passive_revision().map_err(loader_io)?;
            // The object store has up to 256 siblings. Share one bounded
            // portable-name scan only while the same namespace is unchanged.
            let child = if parent.relative == "assets/objects" {
                if self
                    .object_shards
                    .as_ref()
                    .is_none_or(|(stamp, _)| *stamp != revision)
                {
                    let names = parent.directory.portable_child_names().map_err(loader_io)?;
                    parent
                        .directory
                        .inner
                        .directory
                        .validate_revision(&revision)?;
                    self.object_shards = Some((revision, names));
                }
                let (_, names) = self.object_shards.as_ref().expect("observed object shards");
                names
                    .contains_exact(segment)
                    .map_err(loader_io)?
                    .then(|| parent.directory.open_child(segment))
                    .transpose()
            } else {
                parent.directory.open_child_if_exists(segment)
            }
            .map_err(loader_io)?;
            let Some(child) = child else {
                return Ok(false);
            };
            revalidate_batch_child(&parent.directory, &child, segment, &mut revision)?;
            parent.revisions.push((parent.directory, revision));
            parent.directory = child;
            if !parent.relative.is_empty() {
                parent.relative.push('/');
            }
            parent.relative.push_str(segment);
        }
        self.parent = Some(parent);
        Ok(true)
    }
}

/// Exact native extraction admitted only after every file and manifest was published.
pub struct ManagedNativeDirectory {
    operation: ManagedLibraryOperation,
    relative: PortableRelativePath,
    cleanup: Mutex<ManagedNativeCleanup>,
}

#[must_use = "a failed native publication may retain exact cleanup authority"]
pub struct ManagedNativePublicationFailure {
    error: io::Error,
    receipt: Option<ManagedNativeDirectory>,
}

impl ManagedNativePublicationFailure {
    pub fn error(&self) -> &io::Error {
        &self.error
    }

    pub fn into_parts(self) -> (io::Error, Option<ManagedNativeDirectory>) {
        (self.error, self.receipt)
    }
}

impl From<io::Error> for ManagedNativePublicationFailure {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            receipt: None,
        }
    }
}

impl std::fmt::Debug for ManagedNativePublicationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedNativePublicationFailure")
            .field("error", &self.error)
            .field("retains_receipt", &self.receipt.is_some())
            .finish()
    }
}

impl std::fmt::Display for ManagedNativePublicationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, formatter)
    }
}

impl std::error::Error for ManagedNativePublicationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

struct ManagedNativeCleanup {
    parent: ManagedDir,
    name: String,
    directory: ManagedDir,
    guards: Vec<(PortableFileName, NativeFile)>,
    started: bool,
    complete: bool,
}

struct NativeFile {
    guard: ManagedFileGuard,
    // Published bytes are known before any game can use the file. Recovery
    // instead captures exact guards and settles them before any reuse.
    sha256: Option<[u8; 32]>,
}

impl NativeFile {
    fn published(guard: ManagedFileGuard, bytes: &[u8]) -> Self {
        Self {
            guard,
            sha256: Some(Sha256::digest(bytes).into()),
        }
    }

    fn open(&self, directory: &ManagedDir, name: &str) -> Result<FileCapability, LoaderError> {
        let file = directory.inner.directory.open_file(&leaf(name)?)?;
        if !self.guard.identity.matches(&file)? {
            return Err(refused("native file identity changed"));
        }
        if let Err(error) = file.validate_revision(&self.guard.revision) {
            let Some(sha256) = self.sha256 else {
                return Err(error.into());
            };
            file.validate_content(&ExpectedFileContent::immutable(
                self.guard.revision.retained(),
                sha256,
            ))?;
        }
        verify_operation_admission(&directory.inner.operation_pin)?;
        Ok(file)
    }

    fn remove(&self, directory: &ManagedDir, name: &str) -> Result<(), LoaderError> {
        let Some(sha256) = self.sha256 else {
            return directory.remove_guarded_file(name, &self.guard);
        };
        let root = directory.inner.root.clone();
        let transition = root.transition();
        root.settle_locked(&transition)?;
        directory.revalidate_locked(&transition)?;
        let file = self.open(directory, name)?;
        directory
            .remove_file_with_content_locked(
                &transition,
                file,
                ExpectedFileContent::immutable(self.guard.revision.retained(), sha256),
            )
            .map_err(|failure| match failure {
                FileRemovalFailure::NoEffect(error)
                | FileRemovalFailure::AppliedUnsettled(error)
                | FileRemovalFailure::Indeterminate(error) => error,
            })
    }
}

fn report_native_cleanup_failure(stage: &'static str, error: &io::Error) {
    tracing::debug!(
        stage,
        io_error_kind = ?error.kind(),
        native_code = ?error.raw_os_error(),
        "Native directory check failed"
    );
}

impl ManagedNativeDirectory {
    fn publish(&mut self, files: Vec<(PortableFileName, Vec<u8>)>) -> io::Result<()> {
        let cleanup = self
            .cleanup
            .get_mut()
            .map_err(|_| io::Error::other("native cleanup lock was poisoned"))?;
        for (name, bytes) in files {
            self.operation.revalidate()?;
            let result = cleanup
                .directory
                .write_new_exact_retained(name.as_str(), &bytes);
            let retain = |guard| {
                cleanup
                    .guards
                    .push((name, NativeFile::published(guard, &bytes)))
            };
            match result {
                Ok(guard) => retain(guard),
                Err(ManagedCreateOnlyWriteFailure::BeforePromotion(error)) => {
                    return Err(loader_io(error));
                }
                Err(ManagedCreateOnlyWriteFailure::PromotionAttempted { final_guard }) => {
                    if let Some(guard) = final_guard {
                        retain(guard);
                    }
                    return Err(io::Error::other(
                        "native file publication remains unsettled",
                    ));
                }
            }
        }
        cleanup.directory.sync().map_err(loader_io)?;
        cleanup.parent.sync().map_err(loader_io)
    }

    pub fn relative_path(&self) -> &PortableRelativePath {
        &self.relative
    }

    /// Conservative private bookkeeping capacity, excluding shared filesystem
    /// authority. Each guard owns bounded portable names and a file proof.
    pub fn retained_storage_bound(&self) -> io::Result<u64> {
        let cleanup = self
            .cleanup
            .lock()
            .map_err(|_| io::Error::other("native cleanup lock was poisoned"))?;
        cleanup
            .guards
            .capacity()
            .checked_mul(4096)
            .and_then(|bytes| bytes.checked_add(cleanup.name.capacity()))
            .and_then(|bytes| bytes.checked_add(4096))
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or_else(|| io::Error::other("native cleanup storage exceeds capacity"))
    }

    pub fn revalidate(&self) -> io::Result<()> {
        let cleanup = self
            .cleanup
            .lock()
            .map_err(|_| io::Error::other("native cleanup lock was poisoned"))?;
        if cleanup.started {
            return Err(io::Error::other("native directory cleanup has started"));
        }
        self.operation
            .observe_validated(|| self.validate_contents(&cleanup))?
    }

    fn validate_contents(&self, cleanup: &ManagedNativeCleanup) -> io::Result<()> {
        self.operation
            .revalidate()
            .inspect_err(|error| report_native_cleanup_failure("admission", error))?;
        cleanup
            .directory
            .revalidate()
            .map_err(loader_io)
            .inspect_err(|error| report_native_cleanup_failure("directory", error))?;
        let entries: std::collections::HashSet<_> = cleanup
            .directory
            .entries_bounded(cleanup.guards.len() + 1)
            .map_err(loader_io)
            .inspect_err(|error| report_native_cleanup_failure("membership", error))?
            .into_iter()
            .collect();
        if entries.len() != cleanup.guards.len()
            || cleanup
                .guards
                .iter()
                .any(|(name, _)| !entries.contains(OsStr::new(name.as_str())))
        {
            tracing::debug!(
                stage = "membership",
                expected = cleanup.guards.len(),
                observed = entries.len(),
                "Native directory check failed"
            );
            return Err(io::Error::other("native directory entries changed"));
        }
        for (index, (name, file)) in cleanup.guards.iter().enumerate() {
            if let Err(error) = file.open(&cleanup.directory, name.as_str()) {
                tracing::debug!(
                    stage = "file_revision",
                    member_index = index,
                    "Native directory check failed"
                );
                return Err(loader_io(error));
            }
        }
        self.operation
            .revalidate()
            .inspect_err(|error| report_native_cleanup_failure("closing_admission", error))
    }

    /// Settle only this fresh extraction after the process and output readers
    /// have finished. A failure retains progress and native obligations in this
    /// receipt, so its owner must keep it for retry. Blocking capability I/O.
    pub fn settle(&self) -> io::Result<()> {
        let mut cleanup = self
            .cleanup
            .lock()
            .map_err(|_| io::Error::other("native cleanup lock was poisoned"))?;
        if cleanup.complete {
            return Ok(());
        }
        self.operation
            .authority
            .root
            .settle()
            .map_err(loader_io)
            .inspect_err(|error| report_native_cleanup_failure("root_effects", error))?;
        if !cleanup.started {
            self.validate_contents(&cleanup)?;
            cleanup.started = true;
        }
        while let Some((name, file)) = cleanup.guards.last() {
            if let Err(error) = file.remove(&cleanup.directory, name.as_str()) {
                match &error {
                    LoaderError::Io(error) => report_native_cleanup_failure("file_removal", error),
                    _ => tracing::debug!(
                        stage = "file_removal",
                        failure = "managed_check",
                        "Native directory check failed"
                    ),
                }
                // A retained park/removal may have completed despite its first
                // error. Only a settled owner and exact absence advance it.
                self.operation.authority.root.settle().map_err(loader_io)?;
                if cleanup
                    .directory
                    .inspect_regular_file(name.as_str())
                    .map_err(loader_io)?
                    .is_some()
                {
                    return Err(loader_io(error));
                }
            }
            cleanup.guards.pop();
        }
        match cleanup
            .parent
            .settle_remove_exact_empty_child(&cleanup.name, cleanup.directory.clone())
        {
            ManagedExactChildCleanup::Done => {
                cleanup.complete = true;
                Ok(())
            }
            ManagedExactChildCleanup::Known(directory) => {
                cleanup.directory = directory;
                tracing::debug!(
                    stage = "directory_removal",
                    "Native directory settlement refused"
                );
                Err(io::Error::other(
                    "native directory cleanup remains unsettled or contains changed files",
                ))
            }
        }
    }
}

impl ManagedLibraryFile {
    pub fn revision_observation(&self) -> axial_fs::FileRevisionObservation {
        self.guard.revision.observation()
    }

    pub fn size(&self) -> u64 {
        self.guard.size()
    }

    pub fn revalidate(&self) -> io::Result<()> {
        self.operation.revalidate()?;
        if !self
            .directory
            .file_guard_matches(&self.name, &self.guard)
            .map_err(loader_io)?
        {
            return Err(io::Error::other("admitted library file changed"));
        }
        self.operation.revalidate()
    }

    /// Asks the system for the whole file before a program reads it.
    pub fn read_ahead(&self) -> io::Result<()> {
        let guard = &self.guard;
        guard.directory.open_file(&guard.name)?.read_ahead()
    }

    pub fn read_bounded(&self, max_size: u64) -> io::Result<Vec<u8>> {
        self.revalidate()?;
        let bytes = self
            .directory
            .read_guarded_file_bounded(&self.name, &self.guard, max_size)
            .map_err(loader_io)?;
        self.revalidate()?;
        Ok(bytes)
    }

    pub fn sha256_bounded(&self, max_size: u64) -> io::Result<[u8; 32]> {
        self.operation.revalidate()?;
        let digest = self
            .directory
            .sha256_guarded_file_bytes(&self.name, &self.guard, max_size)
            .map_err(loader_io)?;
        self.operation.revalidate()?;
        Ok(digest)
    }

    pub fn sha1_bounded(&self, max_size: u64) -> io::Result<[u8; 20]> {
        let digest = self
            .directory
            .sha1_guarded_file_bytes_with_check(&self.name, &self.guard, max_size, || {
                self.operation.revalidate().map_err(LoaderError::Io)
            })
            .map_err(loader_io)?;
        self.operation.revalidate()?;
        Ok(digest)
    }
}

impl ManagedLibraryAdmission {
    fn filesystem_identity(&self) -> io::Result<axial_fs::DirectoryFilesystemIdentity> {
        match self {
            Self::Root(root) => root
                .anchor
                .identity()
                .map(|identity| identity.filesystem_identity()),
            #[cfg(any(test, feature = "test-support"))]
            Self::Retained(directory) => directory
                .identity()
                .map(|identity| identity.filesystem_identity()),
        }
    }

    fn revalidate(&self, root_identity: axial_fs::DirectoryFilesystemIdentity) -> io::Result<()> {
        if self.filesystem_identity()? != root_identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "retained library identity changed",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ManagedTreeCopyLimits {
    pub max_depth: usize,
    pub max_entries: usize,
    pub max_bytes: u64,
}

#[derive(Debug)]
pub enum ManagedTreeCopyFailure {
    Io(io::Error),
    UnsupportedEntry,
    DepthLimit,
    EntryLimit,
    ByteLimit,
}

impl From<io::Error> for ManagedTreeCopyFailure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<LoaderError> for ManagedTreeCopyFailure {
    fn from(error: LoaderError) -> Self {
        match error {
            LoaderError::Io(error) => Self::Io(error),
            error => Self::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                error.to_string(),
            )),
        }
    }
}

#[derive(Debug)]
pub enum ManagedTreeCopyOutcome {
    Applied(PortableFileName),
    RefusedBeforeMove(ManagedTreeCopyFailure),
    CleanupRetained {
        cause: ManagedTreeCopyFailure,
        cleanup: io::Error,
    },
    Indeterminate(io::Error),
}

#[must_use = "managed tree roots retain the tree's effect settlement authority"]
pub struct ManagedTreeRoot {
    authority: Arc<ManagedTreeAuthority>,
}

struct ManagedTreeAuthority {
    root: ManagedDir,
    lifecycle: Arc<ManagedAuthorityLifecycle>,
}

#[derive(Clone)]
pub struct ManagedTreeOperation {
    authority: Arc<ManagedTreeAuthority>,
    pin: Arc<ManagedOperationPin>,
}

impl std::fmt::Debug for ManagedTreeRoot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedTreeRoot")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ManagedTreeOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedTreeOperation")
            .finish_non_exhaustive()
    }
}

impl Drop for ManagedTreeRoot {
    fn drop(&mut self) {
        self.authority.lifecycle.close();
    }
}

impl ManagedTreeRoot {
    pub fn from_directory(directory: Directory, effects: EffectOwner) -> io::Result<Self> {
        let root = ManagedDir::from_directory(directory, effects).map_err(loader_io)?;
        Self::finish_construction(root)
    }

    fn finish_construction(root: ManagedDir) -> io::Result<Self> {
        root.settle().map_err(loader_io)?;
        let managed = Self {
            authority: Arc::new(ManagedTreeAuthority {
                root,
                lifecycle: ManagedAuthorityLifecycle::new(),
            }),
        };
        managed.revalidate()?;
        Ok(managed)
    }

    pub fn try_acquire(&self) -> io::Result<ManagedTreeOperation> {
        self.authority.try_acquire()
    }

    fn revalidate(&self) -> io::Result<()> {
        self.authority.revalidate()
    }
}

impl ManagedTreeAuthority {
    fn try_acquire(self: &Arc<Self>) -> io::Result<ManagedTreeOperation> {
        self.root.settle().map_err(loader_io)?;
        self.revalidate()?;
        let operation = ManagedTreeOperation {
            authority: Arc::clone(self),
            pin: self.lifecycle.acquire_pin(None)?,
        };
        operation.revalidate()?;
        Ok(operation)
    }

    fn revalidate(&self) -> io::Result<()> {
        self.root.revalidate().map_err(loader_io)
    }
}

impl ManagedTreeOperation {
    pub fn directory(&self) -> io::Result<ManagedTreeDirectory> {
        self.revalidate()?;
        let directory = self
            .authority
            .root
            .with_operation_pin(Arc::clone(&self.pin));
        directory.revalidate().map_err(loader_io)?;
        Ok(ManagedTreeDirectory { directory })
    }

    fn revalidate(&self) -> io::Result<()> {
        self.pin.verify_admission()?;
        self.authority.revalidate()?;
        self.pin.verify_admission()
    }
}

#[derive(Clone)]
pub struct ManagedTreeDirectory {
    directory: ManagedDir,
}

impl std::fmt::Debug for ManagedTreeDirectory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedTreeDirectory")
            .finish_non_exhaustive()
    }
}

struct ManagedTreeBudget {
    remaining_entries: usize,
    remaining_bytes: u64,
    max_depth: usize,
}

impl ManagedTreeBudget {
    fn enter(&self, depth: usize) -> Result<(), ManagedTreeCopyFailure> {
        if depth > self.max_depth {
            Err(ManagedTreeCopyFailure::DepthLimit)
        } else {
            Ok(())
        }
    }

    fn reserve_entry(&mut self) -> Result<(), ManagedTreeCopyFailure> {
        self.remaining_entries = self
            .remaining_entries
            .checked_sub(1)
            .ok_or(ManagedTreeCopyFailure::EntryLimit)?;
        Ok(())
    }

    fn reserve_bytes(&mut self, bytes: u64) -> Result<(), ManagedTreeCopyFailure> {
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(bytes)
            .ok_or(ManagedTreeCopyFailure::ByteLimit)?;
        Ok(())
    }
}

impl ManagedTreeDirectory {
    pub fn settle(&self) -> io::Result<()> {
        self.directory.settle().map_err(loader_io)
    }

    pub fn open_child(&self, name: &str) -> io::Result<Option<Self>> {
        PortableFileName::new_exact(name).map_err(|_| invalid_name())?;
        match self.directory.open_child(name) {
            Ok(directory) => Ok(Some(Self { directory })),
            Err(LoaderError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(loader_io(error)),
        }
    }

    pub fn open_or_create_child(&self, name: &str) -> io::Result<Self> {
        PortableFileName::new_exact(name).map_err(|_| invalid_name())?;
        self.directory
            .open_or_create_child(name)
            .map(|directory| Self { directory })
            .map_err(loader_io)
    }

    /// Once `cancelled`, it undoes what it has copied.
    pub fn copy_tree_no_replace(
        &self,
        source: &Self,
        final_names: &[PortableFileName],
        stage_names: &[PortableFileName],
        limits: ManagedTreeCopyLimits,
        cancelled: &dyn Fn() -> bool,
    ) -> ManagedTreeCopyOutcome {
        self.copy_tree_no_replace_inner(
            source,
            final_names,
            stage_names,
            limits,
            cancelled,
            #[cfg(any(test, feature = "test-support"))]
            None,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn copy_tree_no_replace_with_copy_hook<Hook>(
        &self,
        source: &Self,
        final_names: &[PortableFileName],
        stage_names: &[PortableFileName],
        limits: ManagedTreeCopyLimits,
        cancelled: &dyn Fn() -> bool,
        after_copy: Hook,
    ) -> ManagedTreeCopyOutcome
    where
        Hook: FnOnce() -> io::Result<()> + 'static,
    {
        self.copy_tree_no_replace_inner(
            source,
            final_names,
            stage_names,
            limits,
            cancelled,
            Some(Box::new(after_copy)),
        )
    }

    fn copy_tree_no_replace_inner(
        &self,
        source: &Self,
        final_names: &[PortableFileName],
        stage_names: &[PortableFileName],
        limits: ManagedTreeCopyLimits,
        cancelled: &dyn Fn() -> bool,
        #[cfg(any(test, feature = "test-support"))] after_copy: Option<
            Box<dyn FnOnce() -> io::Result<()>>,
        >,
    ) -> ManagedTreeCopyOutcome {
        if final_names.is_empty()
            || stage_names.is_empty()
            || limits.max_entries == 0
            || limits.max_entries > MAX_MANAGED_TREE_OPERATION_ENTRIES
            || limits.max_depth > MAX_MANAGED_TREE_OPERATION_DEPTH
            || final_names.len() > MAX_MANAGED_TREE_NAME_CANDIDATES
            || stage_names.len() > MAX_MANAGED_TREE_NAME_CANDIDATES
        {
            return ManagedTreeCopyOutcome::RefusedBeforeMove(invalid_plan().into());
        }
        let final_keys = final_names
            .iter()
            .map(PortableFileName::key)
            .collect::<BTreeSet<_>>();
        let stage_keys = stage_names
            .iter()
            .map(PortableFileName::key)
            .collect::<BTreeSet<_>>();
        if final_keys.len() != final_names.len()
            || stage_keys.len() != stage_names.len()
            || !final_keys.is_disjoint(&stage_keys)
        {
            return ManagedTreeCopyOutcome::RefusedBeforeMove(invalid_plan().into());
        }
        if let Err(error) = self
            .directory
            .inner
            .root
            .settle()
            .and_then(|_| source.directory.revalidate())
            .and_then(|_| self.directory.revalidate())
        {
            return ManagedTreeCopyOutcome::RefusedBeforeMove(error.into());
        }
        let final_name = match choose_absent_name(&self.directory, final_names) {
            Ok(name) => name,
            Err(error) => return ManagedTreeCopyOutcome::RefusedBeforeMove(error.into()),
        };
        let (stage_name, stage) = match create_stage_directory(&self.directory, stage_names) {
            Ok(stage) => stage,
            Err(error) => return ManagedTreeCopyOutcome::RefusedBeforeMove(error.into()),
        };
        let source_revision = match source.directory.inner.directory.revision() {
            Ok(revision) => revision,
            Err(error) => {
                return cleanup_tree_failure(&self.directory, &stage_name, stage, error.into());
            }
        };
        let mut budget = ManagedTreeBudget {
            remaining_entries: limits.max_entries,
            remaining_bytes: limits.max_bytes,
            max_depth: limits.max_depth,
        };
        if let Err(cause) = copy_tree_contents(&source.directory, &stage, &mut budget, cancelled) {
            return cleanup_tree_failure(&self.directory, &stage_name, stage, cause);
        }
        if source
            .directory
            .inner
            .directory
            .validate_revision(&source_revision)
            .is_err()
        {
            return cleanup_tree_failure(
                &self.directory,
                &stage_name,
                stage,
                world_source_revision_drift(),
            );
        }
        if let Err(error) = stage.sync() {
            return cleanup_tree_failure(&self.directory, &stage_name, stage, error.into());
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(after_copy) = after_copy
            && let Err(error) = after_copy()
        {
            return cleanup_tree_failure(&self.directory, &stage_name, stage, error.into());
        }
        let final_leaf = match leaf(final_name.as_str()) {
            Ok(name) => name,
            Err(error) => {
                return cleanup_tree_failure(&self.directory, &stage_name, stage, error.into());
            }
        };
        let root = self.directory.inner.root.clone();
        let transition = root.transition();
        if let Err(error) = root
            .settle_locked(&transition)
            .and_then(|()| self.directory.revalidate_locked(&transition))
            .and_then(|()| stage.revalidate_locked(&transition))
        {
            drop(transition);
            return cleanup_tree_failure(&self.directory, &stage_name, stage, error.into());
        }
        match stage
            .inner
            .directory
            .clone()
            .move_no_replace(&self.directory.inner.directory, &final_leaf)
        {
            DirectoryMoveOutcome::Applied(directory) => {
                drop(directory);
                ManagedTreeCopyOutcome::Applied(final_name)
            }
            DirectoryMoveOutcome::NoEffect {
                error,
                item: directory,
            } => {
                drop(directory);
                drop(transition);
                cleanup_tree_failure(&self.directory, &stage_name, stage, error.into())
            }
            DirectoryMoveOutcome::AppliedUnverified(obligation) => {
                let receipt = root.retain_linear_locked(
                    &transition,
                    obligation,
                    EffectOwner::retain_directory_move,
                );
                let _settlement = root.effects.settle();
                match receipt.claim() {
                    DirectoryMoveReceiptOutcome::Applied(directory) => {
                        drop(directory);
                        if let Err(error) = root.settle_locked(&transition) {
                            return ManagedTreeCopyOutcome::Indeterminate(loader_io(error));
                        }
                        ManagedTreeCopyOutcome::Applied(final_name)
                    }
                    DirectoryMoveReceiptOutcome::NoEffect(directory) => {
                        drop(directory);
                        let cause = ManagedTreeCopyFailure::Io(io::Error::other(
                            "world backup publication had no effect",
                        ));
                        let cleanup = retain_tree_cleanup(
                            &transition,
                            ManagedDirDescriptor::capture(&self.directory),
                            stage_name.clone(),
                            ManagedDirDescriptor::capture(&stage),
                        );
                        match cleanup {
                            None => ManagedTreeCopyOutcome::RefusedBeforeMove(cause),
                            Some(cleanup) => {
                                root.retain_continuation_locked(&transition, cleanup);
                                ManagedTreeCopyOutcome::CleanupRetained {
                                    cause,
                                    cleanup: io::Error::new(
                                        io::ErrorKind::WouldBlock,
                                        "world backup cleanup remains retained",
                                    ),
                                }
                            }
                        }
                    }
                    DirectoryMoveReceiptOutcome::Pending(receipt) => {
                        root.retain_continuation_locked(
                            &transition,
                            ManagedEffectContinuation::TreeDirectoryMove {
                                receipt,
                                parent: ManagedDirDescriptor::capture(&self.directory),
                                stage_name,
                                stage: ManagedDirDescriptor::capture(&stage),
                            },
                        );
                        ManagedTreeCopyOutcome::Indeterminate(io::Error::other(
                            "world backup publication remains unsettled",
                        ))
                    }
                }
            }
        }
    }
}

fn world_source_revision_drift() -> ManagedTreeCopyFailure {
    ManagedTreeCopyFailure::Io(io::Error::new(
        io::ErrorKind::WouldBlock,
        "world source changed during backup",
    ))
}

fn choose_absent_name(
    directory: &ManagedDir,
    names: &[PortableFileName],
) -> Result<PortableFileName, LoaderError> {
    for name in names {
        if !directory.has_portably_exact_child_name(name.as_str())? {
            return Ok(name.clone());
        }
    }
    Err(LoaderError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "managed tree has no absent destination name",
    )))
}

fn create_stage_directory(
    parent: &ManagedDir,
    names: &[PortableFileName],
) -> Result<(PortableFileName, ManagedDir), LoaderError> {
    for name in names {
        if parent.has_portably_exact_child_name(name.as_str())? {
            continue;
        }
        match parent.create_child_new(name.as_str()) {
            Ok(directory) => return Ok((name.clone(), directory)),
            Err(LoaderError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(LoaderError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "managed tree has no absent stage name",
    )))
}

fn copy_tree_contents(
    source: &ManagedDir,
    target: &ManagedDir,
    budget: &mut ManagedTreeBudget,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ManagedTreeCopyFailure> {
    struct Frame {
        source: ManagedDir,
        target: ManagedDir,
        source_revision: DirectoryRevision,
        entries: Vec<DirectoryEntry>,
        next_entry: usize,
    }

    impl Frame {
        fn enter(source: ManagedDir, target: ManagedDir) -> Result<Self, ManagedTreeCopyFailure> {
            let source_revision = source.inner.directory.revision()?;
            let entries = source.listing(MAX_MANAGED_TREE_OPERATION_ENTRIES)?;
            Ok(Self {
                source,
                target,
                source_revision,
                entries,
                next_entry: 0,
            })
        }
    }

    budget.enter(0)?;
    if budget.max_depth > MAX_MANAGED_TREE_OPERATION_DEPTH {
        return Err(ManagedTreeCopyFailure::DepthLimit);
    }
    let frame_capacity = budget
        .max_depth
        .checked_add(1)
        .ok_or(ManagedTreeCopyFailure::DepthLimit)?;
    let mut frames = Vec::with_capacity(frame_capacity);
    frames.push(Frame::enter(source.clone(), target.clone())?);

    loop {
        if cancelled() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        let child_depth = frames.len();
        let Some(frame) = frames.last_mut() else {
            break;
        };
        let Some(entry) = frame.entries.get(frame.next_entry).cloned() else {
            let frame = frames.pop().expect("copy frame remains present");
            frame
                .source
                .inner
                .directory
                .validate_revision(&frame.source_revision)
                .map_err(ManagedTreeCopyFailure::Io)?;
            if !frames.is_empty() {
                frame.target.sync()?;
            }
            continue;
        };
        frame.next_entry += 1;
        budget.reserve_entry()?;
        let name = entry
            .utf8_name()
            .ok_or(ManagedTreeCopyFailure::UnsupportedEntry)?;
        PortableFileName::new_exact(name).map_err(|_| ManagedTreeCopyFailure::UnsupportedEntry)?;
        match entry.kind() {
            EntryKind::File => {
                let guard = frame
                    .source
                    .inspect_regular_file(name)?
                    .ok_or(ManagedTreeCopyFailure::UnsupportedEntry)?;
                budget.reserve_bytes(guard.size())?;
                let bytes = frame
                    .source
                    .read_guarded_file_bounded(name, &guard, guard.size())?;
                frame.target.write_new_exact(name, &bytes)?;
            }
            EntryKind::Directory => {
                if child_depth >= frame_capacity {
                    return Err(ManagedTreeCopyFailure::DepthLimit);
                }
                budget.enter(child_depth)?;
                let child_source = frame.source.open_observed_child(&entry)?;
                let child_target = frame.target.create_child_new(name)?;
                frames.push(Frame::enter(child_source, child_target)?);
            }
            EntryKind::Link | EntryKind::Other => {
                return Err(ManagedTreeCopyFailure::UnsupportedEntry);
            }
        }
    }
    Ok(())
}

fn cleanup_tree_failure(
    parent: &ManagedDir,
    stage_name: &PortableFileName,
    stage: ManagedDir,
    cause: ManagedTreeCopyFailure,
) -> ManagedTreeCopyOutcome {
    let root = parent.inner.root.clone();
    let transition = root.transition();
    let parent = ManagedDirDescriptor::capture(parent);
    let stage = ManagedDirDescriptor::capture(&stage);
    let cleanup = if root.settle_locked(&transition).is_ok() {
        retain_tree_cleanup(&transition, parent, stage_name.clone(), stage)
    } else {
        Some(ManagedEffectContinuation::TreeCleanup {
            parent,
            stage_name: stage_name.clone(),
            stage,
        })
    };
    match cleanup {
        None => ManagedTreeCopyOutcome::RefusedBeforeMove(cause),
        Some(cleanup) => {
            root.retain_continuation_locked(&transition, cleanup);
            ManagedTreeCopyOutcome::CleanupRetained {
                cause,
                cleanup: io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!("{} cleanup remains retained", stage_name.as_str()),
                ),
            }
        }
    }
}

fn invalid_name() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "managed leaf name is invalid")
}

fn invalid_plan() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "managed tree copy plan is invalid",
    )
}

fn loader_io(error: LoaderError) -> io::Error {
    match error {
        LoaderError::Io(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error.to_string()),
    }
}

fn leaf(name: &str) -> Result<LeafName, LoaderError> {
    PortableFileName::new_exact(name)
        .map_err(|_| refused("managed leaf name is not portable".to_string()))?;
    LeafName::new(name).map_err(|_| refused("managed leaf name is invalid".to_string()))
}

fn portable_key(name: &str) -> Result<PortablePathKey, LoaderError> {
    PortableFileName::new_exact(name)
        .map(|name| name.key())
        .map_err(|_| refused("managed leaf name is not portable".to_string()))
}

#[cfg(test)]
mod library_lifecycle_tests {
    use super::*;
    use std::time::Duration;

    fn file_batch_fixture() -> (
        tempfile::TempDir,
        ManagedLibraryRoot,
        ManagedLibraryOperation,
    ) {
        let (temporary, root) = managed_library("file-batch");
        std::fs::create_dir_all(temporary.path().join("assets/objects/aa")).unwrap();
        std::fs::write(
            temporary.path().join("assets/objects/aa/first"),
            b"first payload",
        )
        .unwrap();
        std::fs::write(
            temporary.path().join("assets/objects/aa/second"),
            b"second payload",
        )
        .unwrap();
        let operation = root.try_acquire().unwrap();
        (temporary, root, operation)
    }

    fn batch_path(name: &str) -> PortableRelativePath {
        PortableRelativePath::new_exact(&format!("assets/objects/aa/{name}")).unwrap()
    }

    fn require_changed_directory_revision(
        directory: &ManagedDir,
        original: DirectoryRevision,
        path: &Path,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while directory.passive_revision().unwrap() == original {
            assert!(
                std::time::Instant::now() < deadline,
                "directory revision did not advance"
            );
            std::thread::sleep(Duration::from_millis(10));
            let marker = path.join("revision-change");
            std::fs::write(&marker, b"namespace change").unwrap();
            std::fs::remove_file(marker).unwrap();
        }
    }

    #[test]
    fn bounded_sha1_keeps_entry_validation_work_bounded() {
        use std::sync::atomic::Ordering;

        let (temporary, root) = managed_library("bounded-sha1-entry-work");
        std::fs::write(temporary.path().join("artifact.bin"), b"abc").unwrap();
        let operation = root.try_acquire().unwrap();
        let file = operation
            .observe_file(&PortableRelativePath::new_exact("artifact.bin").unwrap())
            .unwrap()
            .unwrap();
        let validations = &root.authority.root.inner.root.directory_revalidations;
        validations.store(0, Ordering::Relaxed);
        let digest = file.sha1_bounded(3).unwrap();
        let validations = validations.load(Ordering::Relaxed);
        assert_eq!(
            hex::encode(&digest),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert!(
            validations <= 7,
            "managed directory revalidations: {validations}"
        );
    }

    #[test]
    fn guarded_sha1_rejects_callback_failure_and_source_changes() {
        for (failure, size, change_at) in [
            ("callback", 128 * 1024, 3),
            ("same-size rewrite", 128 * 1024, 3),
            ("replacement", 128 * 1024, 3),
            ("callback", 1, 4),
            ("same-size rewrite", 1, 4),
            ("replacement", 1, 4),
        ] {
            let (temporary, root) = managed_library("guarded-sha1-changes");
            let bytes = vec![0x5a; size];
            let path = temporary.path().join("artifact.bin");
            std::fs::write(&path, &bytes).unwrap();
            let operation = root.try_acquire().unwrap();
            let file = operation
                .observe_file(&PortableRelativePath::new_exact("artifact.bin").unwrap())
                .unwrap()
                .unwrap();
            let mut checks = 0;
            let result = file.directory.sha1_guarded_file_bytes_with_check(
                &file.name,
                &file.guard,
                bytes.len() as u64,
                || {
                    checks += 1;
                    if checks == change_at {
                        match failure {
                            "callback" => {
                                return Err(refused("cancelled fixture".to_string()));
                            }
                            "same-size rewrite" => {
                                std::fs::write(&path, vec![0xa5; bytes.len()])?;
                            }
                            "replacement" => {
                                std::fs::rename(
                                    &path,
                                    temporary.path().join("previous-artifact.bin"),
                                )?;
                                std::fs::write(&path, &bytes)?;
                            }
                            _ => unreachable!(),
                        }
                    }
                    operation.revalidate().map_err(LoaderError::Io)
                },
            );
            assert!(checks >= change_at, "{failure} callback was not reached");
            assert!(result.is_err(), "accepted {failure} during guarded hashing");
            if failure == "callback" {
                assert_eq!(std::fs::read(path).unwrap(), bytes);
            } else {
                assert!(file.sha1_bounded(bytes.len() as u64).is_err());
            }
        }
    }

    #[test]
    fn file_batch_reuses_one_parent_without_reusing_file_evidence() {
        let (_temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        for (name, bytes) in [
            ("first", &b"first payload"[..]),
            ("second", &b"second payload"[..]),
        ] {
            let file = batch.observe_file(&batch_path(name)).unwrap().unwrap();
            assert_eq!(file.read_bounded(32).unwrap(), bytes);
            assert!(file.sha1_bounded(bytes.len() as u64 - 1).is_err());
            assert_eq!(
                file.sha1_bounded(bytes.len() as u64).unwrap(),
                <[u8; 20]>::from(Sha1::digest(bytes))
            );
        }
        assert!(
            batch
                .observe_file(&batch_path("missing"))
                .unwrap()
                .is_none()
        );
        assert!(
            batch
                .observe_file(&PortableRelativePath::new_exact("assets/missing").unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn file_batch_walks_siblings_after_the_previous_branch_disappears() {
        let (temporary, root, operation) = file_batch_fixture();
        std::fs::create_dir(temporary.path().join("assets/objects/bb")).unwrap();
        std::fs::write(temporary.path().join("assets/objects/bb/next"), b"next").unwrap();
        std::fs::write(temporary.path().join("assets/direct"), b"direct").unwrap();
        std::fs::write(temporary.path().join("top"), b"top").unwrap();
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        std::fs::rename(
            temporary.path().join("assets/objects/aa"),
            temporary.path().join("assets/objects/previous-aa"),
        )
        .unwrap();
        let observations = [
            ("assets/objects/bb/next", &b"next"[..]),
            ("assets/direct", &b"direct"[..]),
            ("top", &b"top"[..]),
            ("assets/objects/bb/next", &b"next"[..]),
        ]
        .map(|(path, expected)| {
            batch
                .observe_file(&PortableRelativePath::new_exact(path).unwrap())
                .ok()
                .flatten()
                .is_some_and(|file| file.read_bounded(32).is_ok_and(|bytes| bytes == expected))
        });
        let preserved = std::fs::read(temporary.path().join("assets/objects/previous-aa/first"))
            .is_ok_and(|bytes| bytes == b"first payload");
        drop((batch, operation, root));
        if observations != [true; 4] || !preserved {
            eprintln!("sibling fixture retained at {}", temporary.keep().display());
        }
        assert_eq!(observations, [true; 4]);
        assert!(preserved);
    }

    #[test]
    fn file_batch_ancestor_move_attempt_preserves_original_authority() {
        for (source, destination, replace) in [
            ("assets", "Assets", false),
            ("assets", "previous-assets", true),
            ("assets/objects", "assets/previous-objects", true),
        ] {
            for hold_files in [false, true] {
                let (temporary, root, operation) = file_batch_fixture();
                let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let paths = [
                        batch_path("first"),
                        batch_path("second"),
                        PortableRelativePath::new_exact("assets/objects/bb/next").unwrap(),
                    ];
                    let payloads: [&[u8]; 3] = [b"first payload", b"second payload", b"next"];
                    std::fs::create_dir(temporary.path().join("assets/objects/bb")).unwrap();
                    std::fs::write(temporary.path().join(paths[2].as_str()), payloads[2]).unwrap();
                    std::fs::write(temporary.path().join("unrelated"), b"preserved").unwrap();
                    let unrelated = operation
                        .observe_file(&PortableRelativePath::new_exact("unrelated").unwrap())
                        .unwrap()
                        .unwrap();
                    let files = paths
                        .each_ref()
                        .map(|path| operation.observe_file(path).unwrap().unwrap());
                    let expected = files.each_ref().map(|file| file.revision_observation());
                    let files = hold_files.then_some(files);
                    let mut same = operation.file_batch();
                    let mut sibling = operation.file_batch();
                    for batch in [&mut same, &mut sibling] {
                        batch.observe_file(&paths[0]).unwrap().unwrap();
                    }
                    let mut same_revision = operation.file_batch();
                    let mut sibling_revision = operation.file_batch();
                    for batch in [&mut same_revision, &mut sibling_revision] {
                        batch.validate_revision(&paths[1], &expected[1]).unwrap();
                    }
                    let from = temporary.path().join(source);
                    let to = temporary.path().join(destination);
                    let parent_path = from.parent().unwrap();
                    let names = || {
                        let mut names = std::fs::read_dir(parent_path)
                            .unwrap()
                            .map(|entry| entry.unwrap().file_name())
                            .collect::<Vec<_>>();
                        names.sort();
                        names
                    };
                    let parent = if source == "assets" {
                        operation.managed_directory().unwrap()
                    } else {
                        operation
                            .managed_directory()
                            .unwrap()
                            .open_child_if_exists("assets")
                            .unwrap()
                            .unwrap()
                    };
                    let journal = temporary.path().join("metadata.sqlite-journal");
                    std::fs::write(&journal, b"unrelated metadata transaction").unwrap();
                    std::fs::remove_file(journal).unwrap();
                    let before = parent.passive_revision().unwrap();
                    let names_before = names();
                    let attempted = std::fs::rename(&from, &to);
                    let moved = attempted.is_ok();
                    let mut checks = Vec::new();
                    if moved {
                        if replace {
                            for (path, bytes) in paths.iter().zip(payloads) {
                                let target = temporary.path().join(path.as_str());
                                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                                std::fs::write(target, bytes).unwrap();
                            }
                        }
                        require_changed_directory_revision(&parent, before, parent_path);
                        checks.push((
                            "same-parent observation refused",
                            same.observe_file(&paths[1]).is_err(),
                        ));
                        checks.push((
                            "sibling observation refused",
                            sibling.observe_file(&paths[2]).is_err(),
                        ));
                        checks.push((
                            "same-parent revision refused",
                            same_revision
                                .validate_revision(&paths[1], &expected[1])
                                .is_err(),
                        ));
                        checks.push((
                            "sibling revision refused",
                            sibling_revision
                                .validate_revision(&paths[2], &expected[2])
                                .is_err(),
                        ));
                        if replace {
                            checks.push((
                                "original file guards refused",
                                files.as_ref().is_none_or(|files| {
                                    files.iter().all(|file| file.revalidate().is_err())
                                }),
                            ));
                            checks.push((
                                "replacement payloads preserved",
                                paths.iter().zip(payloads).all(|(path, bytes)| {
                                    std::fs::read(temporary.path().join(path.as_str()))
                                        .is_ok_and(|observed| observed == bytes)
                                }),
                            ));
                        }
                    } else {
                        checks.push(("refused move kept exact namespace", names() == names_before));
                        checks.push((
                            "same-parent observation unchanged",
                            same.observe_file(&paths[1])
                                .ok()
                                .flatten()
                                .is_some_and(|file| file.revision_observation() == expected[1]),
                        ));
                        checks.push((
                            "sibling observation unchanged",
                            sibling
                                .observe_file(&paths[2])
                                .ok()
                                .flatten()
                                .is_some_and(|file| file.revision_observation() == expected[2]),
                        ));
                        checks.push((
                            "same-parent revision unchanged",
                            same_revision
                                .validate_revision(&paths[1], &expected[1])
                                .is_ok(),
                        ));
                        checks.push((
                            "sibling revision unchanged",
                            sibling_revision
                                .validate_revision(&paths[2], &expected[2])
                                .is_ok(),
                        ));
                        checks.push((
                            "original file guards unchanged",
                            files.as_ref().is_none_or(|files| {
                                files.iter().all(|file| file.revalidate().is_ok())
                            }),
                        ));
                    }
                    checks.push((
                        "unrelated authority preserved",
                        unrelated
                            .read_bounded(32)
                            .is_ok_and(|bytes| bytes == b"preserved"),
                    ));
                    checks.push((
                        "original payloads preserved",
                        paths.iter().zip(payloads).all(|(path, bytes)| {
                            let original = temporary.path().join(path.as_str());
                            let retained = if moved {
                                to.join(original.strip_prefix(&from).unwrap())
                            } else {
                                original
                            };
                            std::fs::read(retained).is_ok_and(|observed| observed == bytes)
                        }),
                    ));
                    let refusal = attempted
                        .as_ref()
                        .err()
                        .map(|error| (error.kind(), error.raw_os_error()));
                    drop((
                        files,
                        same,
                        sibling,
                        same_revision,
                        sibling_revision,
                        unrelated,
                        parent,
                        operation,
                        root,
                    ));
                    if !moved {
                        // A denied fixture mutation is not a post-mutation guard test.
                        // Prove the identical move works after releasing all capabilities.
                        let control = std::fs::rename(&from, &to);
                        checks.push(("unretained move control", control.is_ok()));
                        let after = names();
                        checks.push((
                            "unretained control changed exact spelling",
                            !after.contains(&from.file_name().unwrap().to_os_string())
                                && after.contains(&to.file_name().unwrap().to_os_string()),
                        ));
                    }
                    eprintln!(
                        "ancestor move source={source} destination={destination} hold_files={hold_files} moved={moved} refusal={refusal:?}"
                    );
                    checks
                }));
                let valid = observed
                    .as_ref()
                    .is_ok_and(|checks| checks.iter().all(|(_, valid)| *valid));
                if !valid {
                    eprintln!(
                        "ancestor fixture retained at {}",
                        temporary.keep().display()
                    );
                }
                match observed {
                    Ok(checks) => assert!(
                        valid,
                        "{source} -> {destination}, hold_files={hold_files}: {checks:?}"
                    ),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
        }
    }

    #[test]
    fn file_batch_sibling_absence_does_not_cache_a_missing_branch() {
        let (temporary, root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        let path = PortableRelativePath::new_exact("assets/objects/bb/next").unwrap();
        let missing = batch.observe_file(&path).unwrap().is_none();
        std::fs::create_dir(temporary.path().join("assets/objects/bb")).unwrap();
        std::fs::write(temporary.path().join(path.as_str()), b"next").unwrap();
        let observed = batch
            .observe_file(&path)
            .ok()
            .flatten()
            .is_some_and(|file| file.read_bounded(32).is_ok_and(|bytes| bytes == b"next"));
        drop((batch, operation, root));
        if !missing || !observed {
            eprintln!(
                "sibling absence fixture retained at {}",
                temporary.keep().display()
            );
        }
        assert!(missing && observed);
    }

    #[test]
    fn file_batch_revision_refuses_changed_evidence_and_recovers_after_refusal() {
        for change in [
            "replacement",
            "rewrite",
            "missing",
            "hardlink",
            "directory",
            "foreign",
        ] {
            let (temporary, _root, operation) = file_batch_fixture();
            let first = operation
                .observe_file(&batch_path("first"))
                .unwrap()
                .unwrap();
            let mut expected = first.revision_observation();
            let second = operation
                .observe_file(&batch_path("second"))
                .unwrap()
                .unwrap();
            let mut batch = operation.file_batch();
            batch
                .validate_revision(&batch_path("first"), &expected)
                .unwrap();
            let path = temporary.path().join("assets/objects/aa/first");
            let foreign = if change == "foreign" {
                Some(file_batch_fixture())
            } else {
                None
            };
            match change {
                "replacement" => {
                    std::fs::rename(&path, temporary.path().join("previous")).unwrap();
                    std::fs::write(&path, b"first payload").unwrap();
                }
                "rewrite" => {
                    let deadline = std::time::Instant::now() + Duration::from_secs(2);
                    loop {
                        std::fs::write(&path, b"other payload").unwrap();
                        let changed = operation
                            .observe_file(&batch_path("first"))
                            .unwrap()
                            .unwrap();
                        if changed.revision_observation() != expected {
                            break;
                        }
                        assert!(
                            std::time::Instant::now() < deadline,
                            "file stamp did not change"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                "missing" => std::fs::remove_file(&path).unwrap(),
                "hardlink" => std::fs::hard_link(&path, temporary.path().join("alias")).unwrap(),
                "directory" => {
                    std::fs::remove_file(&path).unwrap();
                    std::fs::create_dir(&path).unwrap();
                }
                "foreign" => {
                    expected = foreign
                        .as_ref()
                        .unwrap()
                        .2
                        .observe_file(&batch_path("first"))
                        .unwrap()
                        .unwrap()
                        .revision_observation();
                }
                _ => unreachable!(),
            }
            assert!(
                batch
                    .validate_revision(&batch_path("first"), &expected)
                    .is_err(),
                "accepted {change}"
            );
            batch
                .validate_revision(&batch_path("second"), &second.revision_observation())
                .unwrap();
            assert_eq!(second.read_bounded(32).unwrap(), b"second payload");
        }
    }

    #[test]
    fn file_batch_preserves_deep_retained_directory_support() {
        let (temporary, owner) = managed_library("deep-file-batch");
        let mut directory = owner.authority.root.inner.directory.clone();
        let mut path = temporary.path().to_path_buf();
        for _ in 0..axial_fs::MAX_REVISION_DEPTH {
            path.push("p");
            std::fs::create_dir(&path).unwrap();
            directory = directory.open_directory(&leaf("p").unwrap()).unwrap();
        }
        std::fs::create_dir(path.join("objects")).unwrap();
        std::fs::write(path.join("objects/first"), b"asset").unwrap();
        let root = ManagedLibraryRoot::from_directory(directory).unwrap();
        let operation = root.try_acquire().unwrap();
        let relative = PortableRelativePath::new_exact("objects/first").unwrap();
        let mut batch = operation.file_batch();
        let file = batch.observe_file(&relative).unwrap().unwrap();
        batch
            .validate_revision(&relative, &file.revision_observation())
            .unwrap();
        assert_eq!(file.read_bounded(5).unwrap(), b"asset");
    }

    #[test]
    fn file_batch_work_stays_bounded_per_observation() {
        use std::sync::atomic::Ordering;

        let (temporary, root, operation) = file_batch_fixture();
        let native_parent = temporary.path().join("cache/natives/retained");
        std::fs::create_dir_all(&native_parent).unwrap();
        let mut retained = Vec::new();
        for index in 0..32 {
            let name = format!("native-{index}");
            std::fs::write(native_parent.join(&name), b"native").unwrap();
            let path =
                PortableRelativePath::new_exact(&format!("cache/natives/retained/{name}")).unwrap();
            let file = operation.observe_file(&path).unwrap().unwrap();
            retained.push((path, file));
            std::fs::write(
                temporary
                    .path()
                    .join(format!("assets/objects/aa/observed-{index}")),
                b"asset",
            )
            .unwrap();
        }
        let comparisons = &root.authority.root.inner.root.file_identity_comparisons;
        let validations = &root.authority.root.inner.root.directory_revalidations;
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        comparisons.store(0, Ordering::Relaxed);
        validations.store(0, Ordering::Relaxed);
        let mut siblings = Vec::new();
        for index in 0..32 {
            let path = batch_path(&format!("observed-{index}"));
            let file = batch.observe_file(&path).unwrap().unwrap();
            assert_eq!(file.size(), 5);
            siblings.push((path, file.revision_observation()));
        }
        assert_eq!(
            comparisons.swap(0, Ordering::Relaxed),
            0,
            "observations compared unrelated retained files"
        );
        let revalidations = validations.swap(0, Ordering::Relaxed);
        assert!(
            revalidations <= 32 * 8,
            "Repeated leaf validation: {revalidations}"
        );

        let path = batch_path("first");
        let expected = operation
            .observe_file(&path)
            .unwrap()
            .unwrap()
            .revision_observation();
        batch.validate_revision(&path, &expected).unwrap();
        comparisons.store(0, Ordering::Relaxed);
        validations.store(0, Ordering::Relaxed);
        for _ in 0..32 {
            batch.validate_revision(&path, &expected).unwrap();
        }
        assert_eq!(
            comparisons.swap(0, Ordering::Relaxed),
            0,
            "revision validation rebuilt file authority"
        );
        let revalidations = validations.load(Ordering::Relaxed);
        assert!(
            revalidations <= 32 * 5,
            "Repeated parent checks: {revalidations}"
        );

        let revisions = || siblings.iter().map(|(path, revision)| (path, revision));
        validations.store(0, Ordering::Relaxed);
        batch.validate_revisions(revisions()).unwrap();
        let grouped = validations.load(Ordering::Relaxed);
        assert!(
            grouped <= 5,
            "Repeated parent checks for siblings: {grouped}"
        );
        std::fs::write(temporary.path().join(siblings[31].0.as_str()), b"changed").unwrap();
        assert!(batch.validate_revisions(revisions()).is_err());

        let (path, expected) = &retained[0];
        let reopened = batch.observe_file(path).unwrap().unwrap();
        assert_eq!(reopened.guard.identity, expected.guard.identity);
        assert_eq!(reopened.read_bounded(6).unwrap(), b"native");
        assert_eq!(comparisons.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn prepared_inputs_recheck_bindings_with_and_without_retained_parents() {
        let (temporary, _root, operation) = file_batch_fixture();
        let capture = |mut budget| {
            let (_, proof) = operation
                .file_batch()
                .observe_input(batch_path("first"), &mut budget)
                .unwrap();
            proof
        };
        let inputs = [capture(0), capture(3)];
        assert!(inputs[0].parents.is_none());
        assert!(inputs[1].parents.is_some());
        let validate = |input| {
            operation
                .observe_validated(|| operation.file_batch().validate_input(input))
                .unwrap()
        };
        for input in &inputs {
            validate(input).unwrap();
        }
        std::fs::write(temporary.path().join("unrelated"), b"new").unwrap();
        for input in &inputs {
            validate(input).unwrap();
        }
        let fresh = capture(3);
        std::fs::write(
            temporary.path().join(batch_path("first").as_str()),
            b"changed",
        )
        .unwrap();
        for input in inputs.iter().chain([&fresh]) {
            assert!(validate(input).is_err());
        }
    }

    #[test]
    fn file_batch_preserves_artifacts_after_an_unrelated_sibling_is_added() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        std::fs::write(temporary.path().join("assets/objects/aa/added"), b"added").unwrap();
        assert_eq!(
            batch
                .observe_file(&batch_path("second"))
                .unwrap()
                .unwrap()
                .read_bounded(32)
                .unwrap(),
            b"second payload"
        );
    }

    #[test]
    fn file_batch_preserves_artifacts_across_unrelated_root_journal_churn() {
        for remove_journal in [false, true] {
            let (temporary, _root, operation) = file_batch_fixture();
            let mut batch = operation.file_batch();
            let first = batch.observe_file(&batch_path("first")).unwrap().unwrap();
            let journal = temporary.path().join("metadata.sqlite-journal");
            std::fs::write(&journal, b"unrelated metadata transaction").unwrap();
            if remove_journal {
                std::fs::remove_file(journal).unwrap();
            }

            first.revalidate().unwrap();
            assert_eq!(first.read_bounded(32).unwrap(), b"first payload");
            assert_eq!(
                operation
                    .observe_file(&batch_path("second"))
                    .unwrap()
                    .unwrap()
                    .read_bounded(32)
                    .unwrap(),
                b"second payload"
            );
            assert_eq!(
                batch
                    .observe_file(&batch_path("second"))
                    .unwrap()
                    .unwrap()
                    .read_bounded(32)
                    .unwrap(),
                b"second payload"
            );
        }
    }

    #[test]
    fn file_batch_root_churn_preserves_replaced_leaf_refusal() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        let first = batch.observe_file(&batch_path("first")).unwrap().unwrap();
        let original_revision = first.revision_observation();
        let journal = temporary.path().join("metadata.sqlite-journal");
        std::fs::write(&journal, b"unrelated metadata transaction").unwrap();
        std::fs::remove_file(journal).unwrap();
        std::fs::rename(
            temporary.path().join("assets/objects/aa/first"),
            temporary.path().join("assets/objects/aa/previous"),
        )
        .unwrap();
        std::fs::write(
            temporary.path().join("assets/objects/aa/first"),
            b"first payload",
        )
        .unwrap();

        assert!(first.revalidate().is_err());
        assert!(first.read_bounded(32).is_err());
        assert!(first.sha1_bounded(32).is_err());
        let replacement = batch.observe_file(&batch_path("first")).unwrap().unwrap();
        assert_ne!(replacement.revision_observation(), original_revision);
        assert_eq!(replacement.read_bounded(32).unwrap(), b"first payload");
        assert_eq!(
            std::fs::read(temporary.path().join("assets/objects/aa/previous")).unwrap(),
            b"first payload"
        );
    }

    #[test]
    fn file_batch_initial_walk_refreshes_only_the_retained_child() {
        for replace_child in [false, true] {
            let (temporary, _root, operation) = file_batch_fixture();
            let directory = operation.managed_directory().unwrap();
            let mut revision = directory.passive_revision().unwrap();
            let child = directory.open_child_if_exists("assets").unwrap().unwrap();
            let journal = temporary.path().join("metadata.sqlite-journal");
            std::fs::write(&journal, b"unrelated metadata transaction").unwrap();
            std::fs::remove_file(journal).unwrap();
            if replace_child {
                std::fs::rename(
                    temporary.path().join("assets"),
                    temporary.path().join("previous-assets"),
                )
                .unwrap();
                std::fs::create_dir(temporary.path().join("assets")).unwrap();
            }

            let result = revalidate_batch_child(&directory, &child, "assets", &mut revision);
            assert_eq!(result.is_ok(), !replace_child);
            if !replace_child {
                directory
                    .inner
                    .directory
                    .validate_revision(&revision)
                    .unwrap();
                child.revalidate().unwrap();
            }
        }
    }

    #[test]
    fn file_batch_finishes_observation_after_root_journal_churn() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        let parent = batch.parent.as_mut().unwrap();
        let revision = parent.directory.passive_revision().unwrap();
        let guard = parent
            .directory
            .inspect_regular_file("second")
            .unwrap()
            .unwrap();
        let journal = temporary.path().join("metadata.sqlite-journal");
        std::fs::write(&journal, b"unrelated metadata transaction").unwrap();
        std::fs::remove_file(journal).unwrap();

        parent
            .finish_observation(&revision, [("second", FileCheck::Guard(&guard))])
            .unwrap();
        assert!(
            parent
                .directory
                .file_guard_matches("second", &guard)
                .unwrap()
        );
    }

    #[test]
    fn file_batch_finishing_refuses_changed_leaf_evidence_or_namespace() {
        for change in ["replacement", "alias", "appearance", "rewrite"] {
            let (temporary, _root, operation) = file_batch_fixture();
            let mut batch = operation.file_batch();
            batch.observe_file(&batch_path("first")).unwrap().unwrap();
            let parent = batch.parent.as_mut().unwrap();
            let name = if change == "appearance" {
                "missing"
            } else {
                "first"
            };
            let revision = parent.directory.passive_revision().unwrap();
            let guard = parent.directory.inspect_regular_file(name).unwrap();
            let path = temporary.path().join("assets/objects/aa");
            match change {
                "replacement" => {
                    std::fs::rename(path.join("first"), path.join("previous")).unwrap();
                    std::fs::write(path.join("first"), b"first payload").unwrap();
                }
                "alias" => match std::fs::create_dir(path.join("First")) {
                    Ok(()) => assert!(
                        parent
                            .directory
                            .file_guard_matches("first", guard.as_ref().unwrap())
                            .unwrap()
                    ),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        let alias = parent
                            .directory
                            .inspect_regular_file("First")
                            .unwrap()
                            .unwrap();
                        assert_eq!(alias.identity, guard.as_ref().unwrap().identity);
                        continue;
                    }
                    Err(error) => panic!("create distinct portable alias: {error}"),
                },
                "appearance" => std::fs::write(path.join("missing"), b"new payload").unwrap(),
                "rewrite" => std::fs::write(path.join("first"), b"other payload").unwrap(),
                _ => unreachable!(),
            }
            assert!(
                parent
                    .finish_observation(
                        &revision,
                        [(
                            name,
                            guard.as_ref().map_or(FileCheck::Missing, FileCheck::Guard)
                        )],
                    )
                    .is_err(),
                "accepted {change} during file observation"
            );
            if let Some(guard) = guard {
                assert!(
                    parent
                        .finish_observation(
                            &revision,
                            [(name, FileCheck::Revision(&guard.revision.observation()))],
                        )
                        .is_err(),
                    "accepted {change} during revision validation"
                );
            }
        }
    }

    #[test]
    fn file_batch_refresh_refuses_a_distinct_portable_ancestor_alias() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        let mut budget = 3;
        let (_, proof) = batch
            .observe_input(batch_path("first"), &mut budget)
            .unwrap();
        match std::fs::create_dir(temporary.path().join("Assets")) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let directory = operation.managed_directory().unwrap();
                assert_eq!(
                    directory.open_child("assets").unwrap().inner.identity,
                    directory.open_child("Assets").unwrap().inner.identity,
                );
                return;
            }
            Err(error) => panic!("create distinct portable alias: {error}"),
        }
        assert!(operation.file_batch().validate_input(&proof).is_err());
        assert!(batch.observe_file(&batch_path("second")).is_err());
        assert_eq!(
            std::fs::read(temporary.path().join("assets/objects/aa/second")).unwrap(),
            b"second payload"
        );
    }

    #[test]
    fn file_batch_refreshes_object_shards_after_namespace_changes() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        batch.observe_file(&batch_path("first")).unwrap().unwrap();
        let objects = temporary.path().join("assets/objects");
        let (directory, before) = batch
            .parent
            .as_ref()
            .unwrap()
            .revisions
            .last()
            .unwrap()
            .clone();
        std::fs::create_dir(objects.join("bb")).unwrap();
        std::fs::write(objects.join("bb/new"), b"new payload").unwrap();
        require_changed_directory_revision(&directory, before, &objects);
        let path = PortableRelativePath::new_exact("assets/objects/bb/new").unwrap();
        assert!(batch.observe_file(&path).unwrap().is_some());
        let before = directory.passive_revision().unwrap();
        std::fs::create_dir(objects.join("CC")).unwrap();
        require_changed_directory_revision(&directory, before, &objects);
        let alias = PortableRelativePath::new_exact("assets/objects/cc/missing").unwrap();
        assert!(batch.observe_file(&alias).is_err());
    }

    #[test]
    fn file_batch_retains_in_place_file_revision_and_hash_checks() {
        let (temporary, _root, operation) = file_batch_fixture();
        let mut batch = operation.file_batch();
        let first = batch.observe_file(&batch_path("first")).unwrap().unwrap();
        let revision = first.revision_observation();
        std::fs::write(
            temporary.path().join("assets/objects/aa/first"),
            b"other payload",
        )
        .unwrap();
        assert!(first.read_bounded(32).is_err());
        assert!(first.sha1_bounded(32).is_err());
        let changed = batch.observe_file(&batch_path("first")).unwrap().unwrap();
        assert_ne!(changed.revision_observation(), revision);
        assert_eq!(changed.read_bounded(32).unwrap(), b"other payload");
    }

    #[test]
    fn batch_hashes_require_exact_size_revision_and_live_root() {
        let (temporary, root, operation) = file_batch_fixture();
        let path = batch_path("first");
        let inspect = |batch: &mut ManagedLibraryFileBatch, size| {
            let (observed, digest) = batch.observe_file_sha1(&path, Some(size)).unwrap();
            (observed.unwrap().revision_observation(), digest)
        };
        let mut batch = operation.file_batch();
        assert!([12, 14].map(|size| inspect(&mut batch, size).1) == [None, None]);
        let (revision, digest) = inspect(&mut batch, 13);
        assert_eq!(digest, Some(Sha1::digest(b"first payload").into()));

        let source = temporary.path().join(path.as_str());
        std::fs::rename(&source, temporary.path().join("original")).unwrap();
        std::fs::write(&source, b"other payload").unwrap();
        assert!(batch.validate_revision(&path, &revision).is_err());
        let (_, changed) = inspect(&mut batch, 13);
        assert_eq!(changed, Some(Sha1::digest(b"other payload").into()));
        drop((batch, operation, root));
    }

    #[test]
    fn file_batch_preserves_hardlink_and_nonregular_leaf_refusal() {
        let (temporary, _root, operation) = file_batch_fixture();
        std::fs::hard_link(
            temporary.path().join("assets/objects/aa/first"),
            temporary.path().join("alias"),
        )
        .unwrap();
        for path in [
            batch_path("first"),
            PortableRelativePath::new_exact("assets/objects/aa").unwrap(),
        ] {
            assert!(operation.observe_file(&path).is_err());
            assert!(operation.file_batch().observe_file(&path).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_batch_preserves_symlink_leaf_refusal() {
        let (temporary, _root, operation) = file_batch_fixture();
        std::os::unix::fs::symlink("first", temporary.path().join("assets/objects/aa/link"))
            .unwrap();
        assert!(operation.observe_file(&batch_path("link")).is_err());
        assert!(
            operation
                .file_batch()
                .observe_file(&batch_path("link"))
                .is_err()
        );
    }

    #[test]
    fn native_recovery_requires_unique_members_and_exact_sizes() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
        let operation = root.try_acquire().unwrap();
        let manifest = ".axial-native-manifest.json";
        for invalid in ["duplicate", "portable alias", "manifest alias", "size"] {
            let native = operation
                .publish_native_directory(vec![
                    (
                        PortableFileName::new_exact("native.bin").unwrap(),
                        b"native".to_vec(),
                    ),
                    (
                        PortableFileName::new_exact("other.bin").unwrap(),
                        b"other".to_vec(),
                    ),
                    (
                        PortableFileName::new_exact(manifest).unwrap(),
                        b"{}".to_vec(),
                    ),
                ])
                .unwrap();
            let path = temporary.path().join(native.relative_path().as_str());
            drop(native);
            let names = match invalid {
                "duplicate" => ["native.bin", "native.bin"],
                "portable alias" => ["native.bin", "NATIVE.BIN"],
                "manifest alias" => ["native.bin", ".AXIAL-NATIVE-MANIFEST.JSON"],
                _ => ["native.bin", "other.bin"],
            };
            let recovered = operation
                .recover_native_directories(16, |_| {
                    Some(
                        names
                            .into_iter()
                            .map(|name| {
                                let content = if name == "other.bin" {
                                    &b"other"[..]
                                } else {
                                    &b"native"[..]
                                };
                                let size = content.len() as u64 + u64::from(invalid == "size");
                                (name.to_owned(), size, Sha1::digest(content).into())
                            })
                            .collect(),
                    )
                })
                .unwrap();
            assert!(
                recovered.is_empty(),
                "{invalid} must not grant cleanup authority"
            );
            assert_eq!(std::fs::read(path.join("native.bin")).unwrap(), b"native");
            assert_eq!(std::fs::read(path.join("other.bin")).unwrap(), b"other");
            assert_eq!(std::fs::read(path.join(manifest)).unwrap(), b"{}");
            // The same directory is recoverable through its complete, exact inventory.
            for native in operation
                .recover_native_directories(16, |_| {
                    Some(vec![
                        ("native.bin".into(), 6, Sha1::digest(b"native").into()),
                        ("other.bin".into(), 5, Sha1::digest(b"other").into()),
                    ])
                })
                .unwrap()
            {
                native.settle().unwrap();
            }
            assert!(!path.exists());
        }
        drop(operation);
        root.settle().unwrap();
    }

    #[test]
    fn native_recovery_bounds_manifest_reads_across_the_whole_batch() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let mut manifest = vec![b' '; 4 << 20];
        manifest[..2].copy_from_slice(b"{}");
        let mut paths = Vec::new();
        for _ in 0..5 {
            let path = temporary.path().join(format!(
                "cache/natives/native-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(".axial-native-manifest.json"), &manifest).unwrap();
            paths.push(path);
        }
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
        let operation = root.try_acquire().unwrap();
        let reads = std::cell::Cell::new(0);
        let recovered = operation
            .recover_native_directories(16, |bytes| {
                assert_eq!(bytes, manifest);
                reads.set(reads.get() + 1);
                Some(Vec::new())
            })
            .unwrap();
        assert_eq!(reads.get(), 4);
        assert_eq!(recovered.len(), 4);
        for directory in &recovered {
            directory.settle().unwrap();
        }
        drop(recovered);
        let remaining: Vec<_> = paths.iter().filter(|path| path.exists()).collect();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            std::fs::read(remaining[0].join(".axial-native-manifest.json")).unwrap(),
            manifest
        );
        let recovered = operation
            .recover_native_directories(16, |_| Some(Vec::new()))
            .unwrap();
        assert_eq!(recovered.len(), 1);
        for directory in &recovered {
            directory.settle().unwrap();
        }
        drop((recovered, operation));
        root.settle().unwrap();
        assert!(paths.iter().all(|path| !path.exists()));
    }

    #[test]
    fn rejected_native_publication_has_no_extraction_receipt() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
        let operation = root.try_acquire().unwrap();
        let failure = match operation.publish_native_directory(Vec::new()) {
            Err(failure) => failure,
            Ok(_) => panic!("empty extraction was accepted"),
        };
        let (error, receipt) = failure.into_parts();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(receipt.is_none());
        assert!(!temporary.path().join("cache").exists());
        drop(operation);
        root.settle().unwrap();
    }

    #[test]
    fn native_content_guards_authenticate_original_bytes_after_metadata_changes() {
        for change in ["metadata", "bytes", "name", "replacement"] {
            let temporary =
                tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
            let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
            let operation = root.try_acquire().unwrap();
            let native = operation
                .publish_native_directory(vec![
                    (
                        PortableFileName::new_exact("native.bin").unwrap(),
                        b"native bytes".to_vec(),
                    ),
                    (
                        PortableFileName::new_exact(".axial-native-manifest.json").unwrap(),
                        b"{}".to_vec(),
                    ),
                ])
                .unwrap();
            let projection = temporary.path().join(native.relative_path().as_str());
            let path = projection.join("native.bin");
            let original_time = std::fs::metadata(&path).unwrap().modified().unwrap();
            let observed = operation
                .observe_file(
                    &PortableRelativePath::new_exact(&format!(
                        "{}/native.bin",
                        native.relative_path().as_str()
                    ))
                    .unwrap(),
                )
                .unwrap()
                .unwrap();
            let writer = std::fs::File::options().write(true).open(&path).unwrap();
            let original = writer.metadata().unwrap().permissions();
            for _ in 0..64 {
                let mut changed = original.clone();
                changed.set_readonly(!original.readonly());
                writer.set_permissions(changed).unwrap();
                writer.set_permissions(original.clone()).unwrap();
                if observed.revalidate().is_err() {
                    break;
                }
            }
            drop(writer);
            assert!(
                observed.revalidate().is_err(),
                "fixture must observe metadata revision drift"
            );
            if change == "bytes" {
                std::fs::write(&path, b"edited bytes").unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(original_time))
                    .unwrap();
            } else if change == "name" {
                std::fs::rename(&path, projection.join("Native.bin")).unwrap();
            } else if change == "replacement" {
                std::fs::rename(&path, temporary.path().join("original.bin")).unwrap();
                std::fs::write(&path, b"native bytes").unwrap();
            }
            if change == "metadata" {
                native.revalidate().unwrap();
                native.settle().unwrap();
                assert!(!projection.exists());
            } else {
                assert!(native.revalidate().is_err(), "{change}");
                assert!(native.settle().is_err(), "{change}");
                assert_eq!(
                    std::fs::read(projection.join(".axial-native-manifest.json")).unwrap(),
                    b"{}"
                );
                let retained = if change == "name" {
                    projection.join("Native.bin")
                } else {
                    path
                };
                assert_eq!(
                    std::fs::read(retained).unwrap(),
                    if change == "bytes" {
                        &b"edited bytes"[..]
                    } else {
                        &b"native bytes"[..]
                    }
                );
            }
            drop((observed, native, operation));
            root.settle().unwrap();
        }
    }

    #[test]
    fn native_extraction_cleanup_removes_only_its_guarded_directory() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
        let operation = root.try_acquire().unwrap();
        let native = operation
            .publish_native_directory(vec![
                (
                    PortableFileName::new_exact("native.bin").unwrap(),
                    b"generated native".to_vec(),
                ),
                (
                    PortableFileName::new_exact(".axial-native-manifest.json").unwrap(),
                    b"{}".to_vec(),
                ),
            ])
            .unwrap();
        let projection = temporary.path().join(native.relative_path().as_str());
        assert!(projection.is_dir());
        native.settle().unwrap();
        native.settle().unwrap();
        assert!(!projection.exists());
        assert!(native.revalidate().is_err());
        drop((native, operation));
        root.settle().unwrap();
    }

    #[test]
    fn native_extraction_cleanup_preserves_replaced_payloads() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).unwrap();
        let operation = root.try_acquire().unwrap();
        let native = operation
            .publish_native_directory(vec![
                (
                    PortableFileName::new_exact("native.bin").unwrap(),
                    b"generated native".to_vec(),
                ),
                (
                    PortableFileName::new_exact(".axial-native-manifest.json").unwrap(),
                    b"{}".to_vec(),
                ),
            ])
            .unwrap();
        let projection = temporary.path().join(native.relative_path().as_str());
        std::fs::rename(
            projection.join("native.bin"),
            temporary.path().join("preserved.bin"),
        )
        .unwrap();
        std::fs::write(projection.join("native.bin"), b"user replacement").unwrap();
        assert!(native.settle().is_err());
        assert_eq!(
            std::fs::read(projection.join("native.bin")).unwrap(),
            b"user replacement"
        );
        assert!(projection.join(".axial-native-manifest.json").exists());
        drop((native, operation));
        root.settle().unwrap();
    }

    fn managed_library(prefix: &str) -> (tempfile::TempDir, ManagedLibraryRoot) {
        let temporary = tempfile::Builder::new()
            .prefix(&format!("axial-managed-library-{prefix}-"))
            .tempdir_in(crate::test_temp_root())
            .expect("temporary managed library");
        let root =
            ManagedLibraryRoot::open_for_test(temporary.path()).expect("open managed library root");
        (temporary, root)
    }

    #[tokio::test]
    async fn retained_root_refuses_displaced_bindings_and_clears_what_is_left() {
        for ancestor in [false, true] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
            let parent = temporary.path().join("parent");
            let path = parent.join("library");
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("artifact.bin"), b"original").unwrap();
            let session = acquire_root_session(&path).unwrap();
            let root = ManagedLibraryRoot::from_directory(session.root().unwrap()).unwrap();
            let operation = root.try_acquire().unwrap();
            let file = operation
                .observe_file(&PortableRelativePath::new_exact("artifact.bin").unwrap())
                .unwrap()
                .unwrap();
            let digest = file.sha1_bounded(8).unwrap();
            let binding = if ancestor { &parent } else { &path };
            let displaced = temporary.path().join("displaced");
            let moved = std::fs::rename(binding, &displaced).is_ok();
            if moved {
                std::fs::create_dir_all(&path).unwrap();
                std::fs::write(path.join("artifact.bin"), b"replacement").unwrap();
                assert!(root.revalidate().is_err());
                assert!(root.try_acquire().is_err());
                assert!(operation.revalidate().is_err());
                assert!(file.sha1_bounded(8).is_err());
                assert_eq!(
                    std::fs::read(path.join("artifact.bin")).unwrap(),
                    b"replacement"
                );
                std::fs::rename(binding, temporary.path().join("replacement")).unwrap();
                std::fs::rename(&displaced, binding).unwrap();
            } else {
                assert!(!displaced.exists());
                operation.revalidate().unwrap();
            }
            root.revalidate().unwrap();
            assert_eq!(file.sha1_bounded(8).unwrap(), digest);
            let directory = operation.managed_directory().unwrap();
            let stage = directory.create_child_new("stage").unwrap();
            let owner = &directory.inner.root;
            {
                let transition = owner.transition();
                owner.retain_continuation_locked(
                    &transition,
                    ManagedEffectContinuation::TreeCleanup {
                        parent: ManagedDirDescriptor::capture(&directory),
                        stage_name: PortableFileName::new_exact("stage").unwrap(),
                        stage: ManagedDirDescriptor::capture(&stage),
                    },
                );
            }
            root.revalidate().unwrap();
            operation.revalidate().unwrap();
            assert!(!path.join("stage").exists());
            let witness = root.witness();
            drop((stage, directory, file, operation));
            root.settle().unwrap();
            drop(root);
            assert!(witness.try_acquire().is_err());
            assert_eq!(
                std::fs::read(path.join("artifact.bin")).unwrap(),
                b"original"
            );
            assert!(matches!(
                session.revoke(),
                axial_fs::RootRevokeOutcome::Revoked
            ));
            if !moved {
                std::fs::rename(binding, displaced).unwrap();
            }
        }
    }

    #[test]
    fn owner_drop_rejects_new_operations_and_witnesses() {
        let (_temporary, root) = managed_library("drop");
        let witness = root.witness();
        drop(root);
        assert!(witness.try_acquire().is_err());
    }

    #[test]
    fn library_root_owns_the_effect_owner_for_its_admitted_binding() {
        let (_temporary, root) = managed_library("owner-binding");
        assert!(
            root.authority
                .root
                .inner
                .root
                .effects
                .anchor_identity()
                .same_filesystem_object(root.authority.root.inner.identity)
        );
        assert_eq!(
            root.binding().expect("root binding"),
            ManagedLibraryBinding(root.authority.root.inner.identity.filesystem_identity())
        );
    }

    #[test]
    fn test_admission_refuses_root_replacement_without_touching_either_tree() {
        let temporary = tempfile::Builder::new()
            .prefix("axial-test-admission-replacement-")
            .tempdir_in(crate::test_temp_root())
            .unwrap();
        let path = temporary.path().join("library");
        let displaced = temporary.path().join("displaced-library");
        let replacement = temporary.path().join("replacement-library");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("artifact.bin"), b"original").unwrap();
        let root = ManagedLibraryRoot::open_for_test(&path).unwrap();
        let operation = root.try_acquire().unwrap();
        let witness = root.witness();
        let file = operation
            .observe_file(&PortableRelativePath::new_exact("artifact.bin").unwrap())
            .unwrap()
            .unwrap();
        let digest = file.sha1_bounded(8).unwrap();

        if std::fs::rename(&path, &displaced).is_err() {
            assert!(!displaced.exists());
            witness.try_acquire().unwrap();
            assert_eq!(file.sha1_bounded(8).unwrap(), digest);
            drop((file, operation, root));
            std::fs::rename(&path, &displaced).unwrap();
            return;
        }
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("artifact.bin"), b"replacement").unwrap();
        assert!(root.revalidate().is_err());
        assert!(root.try_acquire().is_err());
        assert!(witness.try_acquire().is_err());
        assert!(operation.revalidate().is_err());
        assert!(file.sha1_bounded(8).is_err());
        assert_eq!(
            std::fs::read(path.join("artifact.bin")).unwrap(),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(displaced.join("artifact.bin")).unwrap(),
            b"original"
        );

        std::fs::rename(&path, &replacement).unwrap();
        std::fs::rename(&displaced, &path).unwrap();
        root.revalidate().unwrap();
        assert_eq!(file.sha1_bounded(8).unwrap(), digest);
        assert_eq!(
            std::fs::read(replacement.join("artifact.bin")).unwrap(),
            b"replacement"
        );
    }

    #[test]
    fn test_admission_refuses_case_only_root_and_ancestor_renames_after_parent_churn() {
        for rename_root in [true, false] {
            let temporary = tempfile::Builder::new()
                .prefix("axial-test-admission-spelling-")
                .tempdir_in(crate::test_temp_root())
                .unwrap();
            let parent = temporary.path().join("parent");
            let path = parent.join("library");
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("artifact.bin"), b"original").unwrap();
            let root = ManagedLibraryRoot::open_for_test(&path).unwrap();
            let operation = root.try_acquire().unwrap();
            let file = operation
                .observe_file(&PortableRelativePath::new_exact("artifact.bin").unwrap())
                .unwrap()
                .unwrap();
            let digest = file.sha1_bounded(8).unwrap();
            let original = if rename_root { &path } else { &parent };
            let alias = original.with_file_name(if rename_root { "Library" } else { "Parent" });
            let sibling = original.parent().unwrap().join("harmless-sibling");
            std::fs::create_dir(&sibling).unwrap();
            root.revalidate().unwrap();
            assert_eq!(file.sha1_bounded(8).unwrap(), digest);

            if std::fs::rename(original, &alias).is_err() {
                root.revalidate().unwrap();
                operation.revalidate().unwrap();
                assert_eq!(file.sha1_bounded(8).unwrap(), digest);
                drop((file, operation, root));
                std::fs::rename(original, &alias).unwrap();
                continue;
            }
            assert!(root.revalidate().is_err());
            assert!(root.try_acquire().is_err());
            assert!(operation.revalidate().is_err());
            assert!(file.sha1_bounded(8).is_err());

            std::fs::rename(&alias, original).unwrap();
            root.revalidate().unwrap();
            assert_eq!(file.sha1_bounded(8).unwrap(), digest);
            assert_eq!(
                std::fs::read(path.join("artifact.bin")).unwrap(),
                b"original"
            );
            assert!(sibling.is_dir());
        }
    }

    #[tokio::test]
    async fn pinless_tree_cleanup_continuation_settles_with_the_library() {
        let (_temporary, root) = managed_library("tree-continuation");
        let operation = root.try_acquire().expect("operation");
        let directory = operation.managed_directory().expect("managed directory");
        let stage = directory.create_child_new("stage").expect("create stage");
        let owner = directory.inner.root.clone();
        {
            let transition = owner.transition();
            owner.retain_continuation_locked(
                &transition,
                ManagedEffectContinuation::TreeCleanup {
                    parent: ManagedDirDescriptor::capture(&directory),
                    stage_name: PortableFileName::new_exact("stage").expect("stage name"),
                    stage: ManagedDirDescriptor::capture(&stage),
                },
            );
        }
        drop(stage);
        drop(directory);
        drop(operation);
        root.settle().expect("tree cleanup settled");
    }
}

#[cfg(test)]
mod managed_tree_lifecycle_tests {
    use super::*;

    fn managed_tree(prefix: &str) -> (tempfile::TempDir, RootSession, PathBuf, ManagedTreeRoot) {
        let temporary = tempfile::Builder::new()
            .prefix(&format!("axial-managed-tree-{prefix}-"))
            .tempdir_in(crate::test_temp_root())
            .expect("temporary managed tree parent");
        let authority_path = temporary.path().join("authority");
        let tree_path = authority_path.join("tree");
        std::fs::create_dir_all(&tree_path).expect("managed tree directory");
        let session = acquire_root_session(&authority_path).expect("parent root session");
        let parent = session.root().expect("parent directory");
        let tree = parent
            .open_directory(&LeafName::new("tree").expect("tree leaf"))
            .expect("bound tree directory");
        let effects = tree.create_effect_owner().expect("tree effect owner");
        let root = ManagedTreeRoot::from_directory(tree, effects).expect("managed tree root");
        (temporary, session, tree_path, root)
    }

    #[test]
    fn operation_revalidates_the_retained_parent_name_binding() {
        let (temporary, _session, tree_path, root) = managed_tree("parent-binding");
        let operation = root.try_acquire().expect("tree operation");
        let directory = operation.directory().expect("operation directory");
        let displaced = temporary.path().join("displaced-tree");
        std::fs::rename(&tree_path, &displaced).expect("displace bound tree");
        std::fs::create_dir(&tree_path).expect("replace bound tree");
        std::fs::write(tree_path.join("replacement-marker"), b"replacement")
            .expect("write replacement marker");
        assert!(operation.revalidate().is_err());
        assert!(directory.open_or_create_child("must-not-appear").is_err());
        drop((directory, operation));
        assert!(root.try_acquire().is_err());
        assert_eq!(
            std::fs::read(tree_path.join("replacement-marker"))
                .expect("replacement remains readable"),
            b"replacement",
            "acquisition must not settle effects against a lexical replacement",
        );
        assert!(!tree_path.join("must-not-appear").exists());
    }

    #[test]
    fn new_acquisition_recovers_retained_tree_cleanup() {
        let (_temporary, _session, tree_path, root) = managed_tree("acquire-recovery");
        let directory = &root.authority.root;
        let stage = directory.create_child_new("stage").expect("create stage");
        let managed_root = directory.inner.root.clone();
        {
            let transition = managed_root.transition();
            managed_root.retain_continuation_locked(
                &transition,
                ManagedEffectContinuation::TreeCleanup {
                    parent: ManagedDirDescriptor::capture(directory),
                    stage_name: PortableFileName::new_exact("stage").expect("stage name"),
                    stage: ManagedDirDescriptor::capture(&stage),
                },
            );
        }
        drop(stage);

        let operation = root
            .try_acquire()
            .expect("new acquisition recovers retained cleanup");
        assert!(!tree_path.join("stage").exists());
        managed_root
            .require_settled()
            .expect("managed root settled");
        drop(operation);
    }

    #[test]
    fn iterative_tree_copy_completes_child_frames_and_resumes_parent_order() {
        let (_temporary, _session, tree_path, root) = managed_tree("iterative-copy");
        let operation = root.try_acquire().expect("tree operation");
        let directory = operation.directory().expect("operation directory");
        let source = directory
            .open_or_create_child("source")
            .expect("source directory");
        let target = directory
            .open_or_create_child("target")
            .expect("target directory");
        source
            .directory
            .write_new_exact("level.dat", b"level")
            .expect("root file");
        let first_child = source.open_or_create_child("first").expect("first child");
        first_child
            .directory
            .write_new_exact("one.dat", b"one")
            .expect("first child file");
        let second_child = source.open_or_create_child("second").expect("second child");
        second_child
            .directory
            .write_new_exact("two.dat", b"two")
            .expect("second child file");
        drop((first_child, second_child));

        let outcome = target.copy_tree_no_replace(
            &source,
            &[PortableFileName::new_exact("backup").expect("final name")],
            &[PortableFileName::new_exact("stage").expect("stage name")],
            ManagedTreeCopyLimits {
                max_depth: MAX_MANAGED_TREE_OPERATION_DEPTH,
                max_entries: 8,
                max_bytes: 32,
            },
            &|| false,
        );
        assert!(matches!(
            outcome,
            ManagedTreeCopyOutcome::Applied(ref name) if name.as_str() == "backup"
        ));
        let backup = tree_path.join("target").join("backup");
        assert_eq!(
            std::fs::read(backup.join("level.dat")).expect("copied root file"),
            b"level"
        );
        assert_eq!(
            std::fs::read(backup.join("first").join("one.dat")).expect("copied first child"),
            b"one"
        );
        assert_eq!(
            std::fs::read(backup.join("second").join("two.dat")).expect("copied second child"),
            b"two"
        );
        assert!(!tree_path.join("target").join("stage").exists());

        let steps = std::cell::Cell::new(0);
        let cancelled = target.copy_tree_no_replace(
            &source,
            &[PortableFileName::new_exact("cancelled").expect("final name")],
            &[PortableFileName::new_exact("stage").expect("stage name")],
            ManagedTreeCopyLimits {
                max_depth: MAX_MANAGED_TREE_OPERATION_DEPTH,
                max_entries: 8,
                max_bytes: 32,
            },
            &|| steps.replace(steps.get() + 1) == 2,
        );
        assert!(matches!(
            cancelled,
            ManagedTreeCopyOutcome::RefusedBeforeMove(_)
        ));
        let left = std::fs::read_dir(tree_path.join("target")).expect("target entries");
        assert_eq!(left.count(), 1, "only the finished backup stays");

        drop((target, source, directory, operation));
    }

    #[test]
    fn iterative_tree_copy_refuses_depth_before_creating_the_forbidden_child() {
        let (_temporary, _session, tree_path, root) = managed_tree("iterative-depth");
        let operation = root.try_acquire().expect("tree operation");
        let directory = operation.directory().expect("operation directory");
        let source = directory
            .open_or_create_child("source")
            .expect("source directory");
        let target = directory
            .open_or_create_child("target")
            .expect("target directory");
        let mut nested = source.clone();
        for _ in 0..=MAX_MANAGED_TREE_OPERATION_DEPTH {
            nested = nested.open_or_create_child("d").expect("nested source");
        }
        drop(nested);
        let mut budget = ManagedTreeBudget {
            remaining_entries: MAX_MANAGED_TREE_OPERATION_DEPTH + 1,
            remaining_bytes: 0,
            max_depth: MAX_MANAGED_TREE_OPERATION_DEPTH,
        };

        let failure =
            copy_tree_contents(&source.directory, &target.directory, &mut budget, &|| false)
                .expect_err("over-depth source must be refused");
        assert!(matches!(failure, ManagedTreeCopyFailure::DepthLimit));
        let mut copied = tree_path.join("target");
        for _ in 0..MAX_MANAGED_TREE_OPERATION_DEPTH {
            copied.push("d");
            assert!(copied.is_dir(), "admitted depth was not copied");
        }
        assert!(
            !copied.join("d").exists(),
            "forbidden child was created before the depth refusal"
        );

        drop((target, source, directory, operation));
    }

    #[test]
    fn iterative_tree_cleanup_removes_failed_copy_stage() {
        let (_temporary, _session, tree_path, root) = managed_tree("iterative-failed-copy");
        let operation = root.try_acquire().expect("tree operation");
        let directory = operation.directory().expect("operation directory");
        let source = directory
            .open_or_create_child("source")
            .expect("source directory");
        let target = directory
            .open_or_create_child("target")
            .expect("target directory");
        let mut nested = source.clone();
        for _ in 0..=MAX_MANAGED_TREE_OPERATION_DEPTH {
            nested = nested.open_or_create_child("d").expect("nested source");
        }
        drop(nested);

        let outcome = target.copy_tree_no_replace(
            &source,
            &[PortableFileName::new_exact("backup").expect("final name")],
            &[PortableFileName::new_exact("stage").expect("stage name")],
            ManagedTreeCopyLimits {
                max_depth: MAX_MANAGED_TREE_OPERATION_DEPTH,
                max_entries: MAX_MANAGED_TREE_OPERATION_DEPTH + 1,
                max_bytes: 0,
            },
            &|| false,
        );
        assert!(matches!(
            outcome,
            ManagedTreeCopyOutcome::RefusedBeforeMove(ManagedTreeCopyFailure::DepthLimit)
        ));
        assert!(!tree_path.join("target").join("stage").exists());
        assert!(!tree_path.join("target").join("backup").exists());
        target.settle().expect("cleanup effects settled");

        drop((target, source, directory, operation));
    }

    #[test]
    fn source_revision_drift_is_a_retryable_conflict() {
        let ManagedTreeCopyFailure::Io(error) = world_source_revision_drift() else {
            panic!("source revision drift was not an I/O failure");
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    }
}

#[cfg(test)]
mod effect_transition_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn managed_test_root(prefix: &str) -> (tempfile::TempDir, ManagedDir) {
        let temporary = tempfile::Builder::new()
            .prefix(&format!("axial-managed-fs-{prefix}-"))
            .tempdir_in(crate::test_temp_root())
            .expect("temporary managed root");
        let root = ManagedLibraryRoot::open_for_test(temporary.path()).expect("open managed root");
        (temporary, root.authority.root.clone())
    }

    #[test]
    fn effect_transition_blocks_false_clean_observation() {
        let (_temporary, directory) = managed_test_root("false-clean");
        let transition_root = directory.inner.root.clone();
        let observing_root = transition_root.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _transition = transition_root.transition();
            entered_tx.send(()).expect("publish transition entry");
            release_rx.recv().expect("release transition");
        });
        entered_rx.recv().expect("transition entered");

        let (observing_tx, observing_rx) = mpsc::channel();
        let (observed_tx, observed_rx) = mpsc::channel();
        let observer = std::thread::spawn(move || {
            observing_tx.send(()).expect("publish observer start");
            observed_tx
                .send(observing_root.require_settled())
                .expect("publish settlement observation");
        });
        observing_rx.recv().expect("observer started");
        assert!(
            observed_rx.recv_timeout(Duration::from_millis(25)).is_err(),
            "require_settled observed a false-clean transition window"
        );
        release_tx.send(()).expect("release transition holder");
        assert!(
            observed_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("settlement observation")
                .is_ok()
        );
        holder.join().expect("transition holder");
        observer.join().expect("transition observer");
    }

    #[test]
    fn tree_cleanup_retry_removes_only_the_exact_stage_binding() {
        let (_temporary, root) = managed_test_root("tree-cleanup");
        let parent = root.create_child_new("parent").expect("create parent");
        let stage = parent.create_child_new("stage").expect("create stage");
        stage
            .write_new_exact("payload.bin", b"payload")
            .expect("write stage payload");
        let root_owner = root.inner.root.clone();
        let transition = root_owner.transition();
        let cleanup = retain_tree_cleanup(
            &transition,
            ManagedDirDescriptor::capture(&parent),
            PortableFileName::new_exact("stage").expect("stage name"),
            ManagedDirDescriptor::capture(&stage),
        );
        assert!(cleanup.is_none(), "exact stage cleanup did not settle");
        drop(transition);
        assert!(parent.open_child("stage").is_err_and(|error| {
            matches!(error, LoaderError::Io(error) if error.kind() == io::ErrorKind::NotFound)
        }));
    }

    #[cfg(unix)]
    #[test]
    fn private_tree_cleanup_removes_unsupported_entries_without_following_them() {
        use std::os::unix::fs::symlink;

        let (temporary, root) = managed_test_root("cleanup-retention");
        let parent = root.create_child_new("parent").expect("create parent");
        let stage = parent.create_child_new("stage").expect("create stage");
        let link = temporary.path().join("parent/stage/unsupported-link");
        symlink("missing-target", &link).expect("create unsupported stage entry");
        let outcome = cleanup_tree_failure(
            &parent,
            &PortableFileName::new_exact("stage").expect("stage name"),
            stage,
            ManagedTreeCopyFailure::UnsupportedEntry,
        );
        assert!(matches!(
            outcome,
            ManagedTreeCopyOutcome::RefusedBeforeMove(_)
        ));
        assert_eq!(
            root.inner
                .root
                .continuations
                .lock()
                .expect("continuation registry")
                .receipts
                .len(),
            0
        );
        assert!(parent.open_child("stage").is_err_and(|error| {
            matches!(error, LoaderError::Io(error) if error.kind() == io::ErrorKind::NotFound)
        }));
    }

    #[test]
    fn retained_tree_owner_retries_after_request_handles_drop() {
        let (_temporary, root) = managed_test_root("retained-tree-owner");
        let tree_owner = ManagedTreeDirectory {
            directory: root.clone(),
        };
        let stage = root.create_child_new("stage").expect("create stage");
        let owner = root.inner.root.clone();
        {
            let transition = owner.transition();
            owner.retain_continuation_locked(
                &transition,
                ManagedEffectContinuation::TreeCleanup {
                    parent: ManagedDirDescriptor::capture(&root),
                    stage_name: PortableFileName::new_exact("stage").expect("stage name"),
                    stage: ManagedDirDescriptor::capture(&stage),
                },
            );
        }
        drop(stage);
        drop(root);
        drop(owner);

        tree_owner
            .settle()
            .expect("retained tree owner settles cleanup");
        assert!(
            tree_owner
                .open_child("stage")
                .expect("inspect settled stage")
                .is_none()
        );
    }

    #[test]
    fn refused_guarded_move_preserves_both_exact_bindings() {
        let (_temporary, root) = managed_test_root("refused-move-projection");
        let mut source = root
            .write_new_exact_retained("source.bin", b"source")
            .expect("promote source");
        let destination = root
            .create_child_new("destination")
            .expect("create destination");
        let occupied = destination
            .write_new_exact_retained("occupied.bin", b"occupied")
            .expect("promote occupied destination");

        assert!(
            root.rename_guarded_file_no_replace(
                "source.bin",
                &mut source,
                &destination,
                "occupied.bin",
            )
            .is_err()
        );
        assert!(
            root.file_guard_matches("source.bin", &source)
                .expect("source guard remains exact")
        );
        assert!(
            destination
                .file_guard_matches("occupied.bin", &occupied)
                .expect("destination guard remains exact")
        );
    }

    #[test]
    fn settled_applied_move_reprojects_the_complete_guard() {
        let (_temporary, root) = managed_test_root("settled-move-reprojection");
        let mut guard = root
            .write_new_exact_retained("source.bin", b"source")
            .expect("promote source");
        let destination = root
            .create_child_new("destination")
            .expect("create destination");
        let source = root
            .inner
            .directory
            .open_file(&leaf("source.bin").expect("source leaf"))
            .expect("open source capability");
        let moved = match source.move_no_replace(
            &destination.inner.directory,
            &leaf("moved.bin").expect("destination leaf"),
        ) {
            FileMoveOutcome::Applied(file) => file,
            other => panic!("direct move did not apply: {other:?}"),
        };
        guard.identity.replace_capability(moved);

        assert!(
            destination
                .reproject_guard_at("moved.bin", &mut guard)
                .expect("reproject settled move")
        );
        assert!(
            !root
                .file_guard_matches("source.bin", &guard)
                .expect("source binding is retired")
        );
        assert!(
            destination
                .file_guard_matches("moved.bin", &guard)
                .expect("destination binding is exact")
        );
    }

    #[test]
    fn applied_move_metadata_drift_requires_authenticated_reprojection() {
        let (_temporary, root) = managed_test_root("drifted-move-reprojection");
        let mut guard = root
            .write_new_exact_retained("source.bin", b"first")
            .expect("promote source");
        let destination = root
            .create_child_new("destination")
            .expect("create destination");
        let source = root
            .inner
            .directory
            .open_file(&leaf("source.bin").expect("source leaf"))
            .expect("open source capability");
        let moved = match source.move_no_replace(
            &destination.inner.directory,
            &leaf("moved.bin").expect("destination leaf"),
        ) {
            FileMoveOutcome::Applied(file) => file,
            other => panic!("direct move did not apply: {other:?}"),
        };
        std::fs::write(destination.inner.path.join("moved.bin"), b"changed")
            .expect("mutate applied destination");

        assert!(
            refresh_moved_file_guard(
                &mut guard,
                &destination,
                leaf("moved.bin").expect("destination leaf"),
                moved,
            )
            .is_err(),
            "metadata drift must not be blessed as a normal applied move"
        );
        assert_eq!(guard.size(), 5, "failed refresh retained the old receipt");
        assert!(
            destination
                .reproject_guard_at("moved.bin", &mut guard)
                .expect("reproject retained physical identity")
        );
        assert_eq!(guard.size(), 7);
        assert_eq!(
            destination
                .read_guarded_file_bounded("moved.bin", &guard, 7)
                .expect("authenticate reprojected bytes"),
            b"changed"
        );
    }
}
