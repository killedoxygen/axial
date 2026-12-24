//! Verified immutable library inputs become create-only, process-writable instance files.

use super::coordinator::LaunchError;
use crate::{files::ScopedDirectory, install::artifacts::GameLibraries, tasks::CancellationToken};
use axial_fs::{
    DirectoryCreateObligation, DirectoryCreateOutcome, DirectoryCreatePreservation,
    DirectoryCreateResolution, DirectoryListingState, EntryKind, FileCapability, FileRevision,
    LeafName, SyncMode, leaf_names_equivalent,
};
use axial_minecraft::{
    download::{
        CreateOnlyTransferTarget, ExpectedTransferDigests, ManagedTransferAuthority,
        TransferCancellation, TransferCleanupObligation, TransferCleanupResolution,
        TransferContract, TransferFailureKind, TransferOutcome, TransferPublicationObligation,
        TransferPublicationOutcome, TransferUnsettledObligation, VerifiedTransferDiscardObligation,
        VerifiedTransferDiscardOutcome, transfer_cancellation_channel,
    },
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation},
};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkOwner, PhysicalWorkParallelism, PhysicalWorkRequest,
    process_physical_work,
};
use sha1::{Digest, Sha1};
use std::{
    borrow::Borrow,
    io::{self, Read},
    num::NonZeroU64,
    sync::{Arc, Mutex},
};

const MAX_DIRECTORY_ENTRIES: usize = 16_384;
pub(super) const FILE_CHECK_BATCH: usize = 128;
// Covers bounded namespace listings (16k names), the current directory ancestry
// (512-byte paths), 200k asset references, 128 target proofs/keys and copy scratch.
pub(super) const SCRATCH_BYTES: u64 = 64 << 20;
/// A proof of prepared game libraries reserves their whole scratch before it
/// starts any worker.
pub(super) const REVALIDATION: PhysicalWorkRequest =
    PhysicalWorkRequest::foreground(PhysicalIoClass::Read, SCRATCH_BYTES);

pub(super) struct Prepared {
    directory: ScopedDirectory,
    sources: Vec<ManagedLibraryFile>,
    files: Vec<FileProof>,
}

impl Prepared {
    /// Runs under the caller's `REVALIDATION` admission.
    pub(super) fn revalidate(&self, _admitted: &PhysicalWorkParallelism) -> io::Result<()> {
        self.check()
    }

    fn check(&self) -> io::Result<()> {
        self.directory.revalidate()?;
        for source in &self.sources {
            source.revalidate()?;
        }
        check_files(&self.directory, &self.files)
    }
}

/// Content proof on the original handle; close each group with `check_files`.
pub(super) struct FileProof {
    name: LeafName,
    file: FileCapability,
    revision: FileRevision,
}

/// The accepted launch task retains this alongside its instance admission.
pub(super) struct Retention {
    pub(super) game: ScopedDirectory,
    pending: Mutex<Option<Effect>>,
    pub(super) work: PhysicalWorkOwner,
}

impl Retention {
    pub(super) fn new(game: ScopedDirectory) -> Self {
        Self {
            game,
            pending: Mutex::new(None),
            work: process_physical_work(),
        }
    }

    #[cfg(test)]
    pub(super) fn isolated_for_test(game: ScopedDirectory) -> Self {
        Self {
            work: PhysicalWorkOwner::isolated_for_test(),
            ..Self::new(game)
        }
    }

    fn retain(&self, effect: Effect) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert!(
            pending.is_none(),
            "one sequential game-library effect is retained"
        );
        *pending = Some(effect);
    }

    fn has_pending(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    fn reconcile(&self) -> bool {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *pending = pending.take().and_then(Effect::reconcile);
        pending.is_none()
    }
}

/// Shared read validation; file effects retain their own full admission.
pub(super) fn observe_preparation<T>(
    library: &ManagedLibraryOperation,
    game: &ScopedDirectory,
    prepare: impl FnOnce() -> Result<T, LaunchError>,
) -> Result<T, LaunchError> {
    let mut observed = None;
    let closing = library
        .observe_validated(|| {
            game.capability().observe_validated(|| {
                observed = Some((|| {
                    library
                        .revalidate()
                        .map_err(|_| LaunchError::InstallUnavailable)?;
                    game.revalidate()
                        .map_err(|_| LaunchError::PreparationFailed)?;
                    let result = prepare()?;
                    library
                        .revalidate()
                        .map_err(|_| LaunchError::InstallUnavailable)?;
                    game.revalidate()
                        .map_err(|_| LaunchError::PreparationFailed)?;
                    Ok(result)
                })());
            })
        })
        .and_then(|closing| closing);
    match (observed, closing) {
        (Some(Err(error)), _) => Err(error),
        (Some(Ok(value)), Ok(())) => Ok(value),
        _ => Err(LaunchError::PreparationFailed),
    }
}

pub(super) async fn prepare(
    inputs: GameLibraries,
    library: &ManagedLibraryOperation,
    retention: Arc<Retention>,
    cancellation: &CancellationToken,
) -> Result<Prepared, LaunchError> {
    if cancellation.is_cancelled() {
        return Err(LaunchError::Cancelled);
    }
    let admission = retention
        .work
        .admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Write,
            SCRATCH_BYTES,
        ))
        .await
        .map_err(super::coordinator::physical_work_error)?;
    let (sender, cancelled) = transfer_cancellation_channel();
    let library = library.clone();
    let work = admission.run(move |_| {
        if cancelled.is_cancelled() {
            return Err(LaunchError::Cancelled);
        }
        observe_preparation(&library, &retention.game, || {
            let directory = prepare_directory(
                &retention,
                &retention.game,
                &LeafName::new("lib").expect("fixed game library directory"),
            )?;
            let mut files = Vec::with_capacity(inputs.sources.len());
            if inputs.sources.len() != inputs.requirements.entries().len() {
                return Err(LaunchError::InstallUnavailable);
            }
            for (source, requirement) in inputs.sources.iter().zip(inputs.requirements.entries()) {
                if cancelled.is_cancelled() {
                    return Err(LaunchError::Cancelled);
                }
                source
                    .revalidate()
                    .map_err(|_| LaunchError::InstallUnavailable)?;
                let name = LeafName::new(requirement.file_name())
                    .map_err(|_| LaunchError::InstallUnavailable)?;
                let digest: [u8; 20] = hex::decode(requirement.sha1())
                    .ok()
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or(LaunchError::InstallUnavailable)?;
                files.push(prepare_file(
                    || Ok(source),
                    &directory,
                    name,
                    requirement.size(),
                    digest,
                    &retention,
                    cancelled.clone(),
                    SyncMode::Full,
                )?);
            }
            let prepared = Prepared {
                directory,
                sources: inputs.sources,
                files,
            };
            prepared
                .check()
                .map_err(|_| LaunchError::PreparationFailed)?;
            Ok(prepared)
        })
    });
    tokio::pin!(work);
    let result = tokio::select! {
        biased;
        _ = cancellation.cancelled() => { sender.cancel(); work.await },
        result = &mut work => result,
    };
    // A stopped mutation worker cannot prove native settlement. Panic keeps
    // the accepted task's exact admission and retention visibly unsettled.
    result.expect("game-library copy worker was interrupted")
}

pub(super) async fn settle(retention: Arc<Retention>) {
    if !retention.has_pending() {
        return;
    }
    tracing::warn!(
        stage = "game_library_settlement",
        "Launch retains unresolved game-library file effects."
    );
    loop {
        if let Ok(admission) = retention
            .work
            .admit(PhysicalWorkRequest::foreground(
                PhysicalIoClass::Write,
                SCRATCH_BYTES,
            ))
            .await
        {
            let retained = retention.clone();
            if admission
                .run(move |_| retained.reconcile())
                .await
                .expect("game-library settlement worker was interrupted")
            {
                return;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn exact_entry(directory: &ScopedDirectory, name: &LeafName) -> io::Result<Option<EntryKind>> {
    let listing = directory.entries(MAX_DIRECTORY_ENTRIES)?;
    if listing.state() != DirectoryListingState::Complete {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut matches = listing
        .entries()
        .iter()
        .filter(|entry| leaf_names_equivalent(entry.name(), name.as_os_str()));
    let Some(entry) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() || entry.name() != name.as_os_str() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(entry.kind()))
}

pub(super) fn prepare_directory(
    retention: &Retention,
    parent: &ScopedDirectory,
    name: &LeafName,
) -> Result<ScopedDirectory, LaunchError> {
    let capability = match exact_entry(parent, name).map_err(|_| LaunchError::PreparationFailed)? {
        Some(EntryKind::Directory) => parent
            .capability()
            .open_directory(name)
            .map_err(|_| LaunchError::PreparationFailed)?,
        Some(_) => return Err(LaunchError::PreparationFailed),
        None => match parent.capability().create_directory(name) {
            DirectoryCreateOutcome::Created(directory) => directory,
            DirectoryCreateOutcome::NoEffect(_) => {
                if exact_entry(parent, name).ok() != Some(Some(EntryKind::Directory)) {
                    return Err(LaunchError::PreparationFailed);
                }
                parent
                    .capability()
                    .open_directory(name)
                    .map_err(|_| LaunchError::PreparationFailed)?
            }
            DirectoryCreateOutcome::AppliedUnverified(effect) => match effect.reconcile() {
                DirectoryCreateResolution::Created(directory) => directory,
                DirectoryCreateResolution::Indeterminate(effect) => {
                    retention.retain(Effect::Directory(effect));
                    return Err(LaunchError::PreparationFailed);
                }
            },
            DirectoryCreateOutcome::CreatedUnclassified { preservation, .. } => {
                if let Err(effect) = preservation.acknowledge_preserved() {
                    retention.retain(Effect::Preservation(effect));
                }
                return Err(LaunchError::PreparationFailed);
            }
        },
    };
    ScopedDirectory::from_admitted(capability, parent.pin().clone())
        .map_err(|_| LaunchError::PreparationFailed)
}

fn existing_file(
    directory: &ScopedDirectory,
    name: &LeafName,
    size: u64,
    digest: [u8; 20],
) -> io::Result<Option<FileProof>> {
    let file = match directory.capability().open_file(name) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    file_proof(name, file, size, digest).map(Some)
}

fn file_proof(
    name: &LeafName,
    file: FileCapability,
    size: u64,
    digest: [u8; 20],
) -> io::Result<FileProof> {
    let revision = file.revision()?;
    if revision.size() != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut reader = file.reader(size)?;
    let mut buffer = [0; 64 << 10];
    let mut hasher = Sha1::new();
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    reader.finish()?;
    if <[u8; 20]>::from(hasher.finalize()) != digest {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.validate_revision(&revision)?;
    Ok(FileProof {
        name: name.clone(),
        file,
        revision,
    })
}

/// Closes the namespace observation after hashing, retaining each original handle.
pub(super) fn check_files(directory: &ScopedDirectory, files: &[FileProof]) -> io::Result<()> {
    for chunk in files.chunks(FILE_CHECK_BATCH) {
        let exact = directory
            .observe_exact_files(
                chunk.iter().map(|file| file.name.clone()).collect(),
                MAX_DIRECTORY_ENTRIES,
            )
            .map_err(|error| {
                if error.kind() == io::ErrorKind::WouldBlock {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "game-file namespace is unstable",
                    )
                } else {
                    error
                }
            })?;
        if exact.iter().any(|present| !present) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for file in chunk {
            file.file.validate_revision(&file.revision)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_file<S: Borrow<ManagedLibraryFile>>(
    source: impl FnOnce() -> Result<S, LaunchError>,
    directory: &ScopedDirectory,
    name: LeafName,
    size: u64,
    digest: [u8; 20],
    retention: &Retention,
    cancellation: TransferCancellation,
    sync: SyncMode<'_>,
) -> Result<FileProof, LaunchError> {
    if cancellation.is_cancelled() {
        return Err(LaunchError::Cancelled);
    }
    if let Some(file) =
        existing_file(directory, &name, size, digest).map_err(|_| LaunchError::PreparationFailed)?
    {
        return Ok(file);
    }
    let input = source()?;
    let source = input.borrow();
    source
        .revalidate()
        .map_err(|_| LaunchError::InstallUnavailable)?;
    let contract = TransferContract::authenticated_exact(
        NonZeroU64::new(size).ok_or(LaunchError::InstallUnavailable)?,
        ExpectedTransferDigests::sha1(digest),
    )
    .map_err(|_| LaunchError::InstallUnavailable)?;
    let target = CreateOnlyTransferTarget::new(
        directory
            .capability()
            .admit_transient_destination(name.clone())
            .map_err(|_| LaunchError::PreparationFailed)?,
        ManagedTransferAuthority::retain(Arc::new(directory.clone())),
    );
    match source.copy_create_only(target, contract, cancellation.clone()) {
        TransferOutcome::Complete(verified) => {
            if cancellation.is_cancelled() {
                if let Some(effect) = discard(verified.discard()) {
                    retention.retain(effect);
                }
                return Err(LaunchError::Cancelled);
            }
            let outcome = match verified.publish_create_new_with_sync(sync) {
                TransferPublicationOutcome::Pending(effect) => effect.reconcile(),
                outcome => outcome,
            };
            match outcome {
                TransferPublicationOutcome::Published { file, .. } => {
                    return file_proof(&name, file, size, digest)
                        .map_err(|_| LaunchError::PreparationFailed);
                }
                TransferPublicationOutcome::NoEffect { verified, .. } => {
                    if let Some(effect) = discard(verified.discard()) {
                        retention.retain(effect);
                        return Err(LaunchError::PreparationFailed);
                    }
                }
                TransferPublicationOutcome::Pending(effect) => {
                    retention.retain(Effect::Publication(effect));
                    return Err(LaunchError::PreparationFailed);
                }
            }
        }
        TransferOutcome::Failed { report, .. } => {
            return Err(if report.last() == TransferFailureKind::Cancelled {
                LaunchError::Cancelled
            } else {
                LaunchError::PreparationFailed
            });
        }
        TransferOutcome::CleanupPending(effect) => {
            match effect.reconcile() {
                TransferCleanupResolution::Discarded { .. } => {}
                TransferCleanupResolution::Pending(effect) => {
                    retention.retain(Effect::Cleanup(effect))
                }
            }
            return Err(if cancellation.is_cancelled() {
                LaunchError::Cancelled
            } else {
                LaunchError::PreparationFailed
            });
        }
        TransferOutcome::Unsettled(effect) => {
            retention.retain(Effect::Unsettled { _effect: effect });
            return Err(LaunchError::PreparationFailed);
        }
    }
    existing_file(directory, &name, size, digest)
        .map_err(|_| LaunchError::PreparationFailed)?
        .ok_or(LaunchError::PreparationFailed)
}

enum Effect {
    Directory(DirectoryCreateObligation),
    Preservation(DirectoryCreatePreservation),
    Cleanup(TransferCleanupObligation),
    Publication(TransferPublicationObligation),
    Discard(VerifiedTransferDiscardObligation),
    /// Nothing can settle this one. It keeps what it holds until the application ends.
    Unsettled {
        _effect: TransferUnsettledObligation,
    },
}

fn discard(outcome: VerifiedTransferDiscardOutcome) -> Option<Effect> {
    match outcome {
        VerifiedTransferDiscardOutcome::Discarded { .. } => None,
        VerifiedTransferDiscardOutcome::Pending(effect) => match effect.reconcile() {
            VerifiedTransferDiscardOutcome::Discarded { .. } => None,
            VerifiedTransferDiscardOutcome::Pending(effect) => Some(Effect::Discard(effect)),
        },
    }
}

impl Effect {
    fn reconcile(self) -> Option<Self> {
        match self {
            Self::Directory(effect) => match effect.reconcile() {
                DirectoryCreateResolution::Created(_) => None,
                DirectoryCreateResolution::Indeterminate(effect) => Some(Self::Directory(effect)),
            },
            Self::Preservation(effect) => {
                effect.acknowledge_preserved().err().map(Self::Preservation)
            }
            Self::Cleanup(effect) => match effect.reconcile() {
                TransferCleanupResolution::Discarded { .. } => None,
                TransferCleanupResolution::Pending(effect) => Some(Self::Cleanup(effect)),
            },
            Self::Publication(effect) => match effect.reconcile() {
                TransferPublicationOutcome::Published { .. } => None,
                TransferPublicationOutcome::NoEffect { verified, .. } => {
                    discard(verified.discard())
                }
                TransferPublicationOutcome::Pending(effect) => Some(Self::Publication(effect)),
            },
            Self::Discard(effect) => discard(effect.reconcile()),
            effect @ Self::Unsettled { .. } => Some(effect),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::library::{LibraryLifecycle, LibraryOpenOutcome};
    use axial_minecraft::portable_path::PortableRelativePath;

    const DIGEST: [u8; 20] = [
        0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50, 0xc2,
        0x6c, 0x9c, 0xd0, 0xd8, 0x9d,
    ];

    #[cfg(unix)]
    pub(in crate::launch) fn prepare_abc_copy(
        game: ScopedDirectory,
        source: ManagedLibraryFile,
    ) -> Prepared {
        let retention = Retention {
            work: PhysicalWorkOwner::isolated_for_test(),
            ..Retention::new(game)
        };
        let directory = lib_directory(&retention).unwrap();
        let (_sender, cancellation) = transfer_cancellation_channel();
        let file = prepare_file(
            || Ok(&source),
            &directory,
            LeafName::new("required.jar").unwrap(),
            3,
            DIGEST,
            &retention,
            cancellation,
            SyncMode::Full,
        )
        .unwrap();
        check_files(&directory, std::slice::from_ref(&file)).unwrap();
        assert!(!retention.has_pending());
        Prepared {
            directory,
            sources: vec![source],
            files: vec![file],
        }
    }

    struct Fixture {
        _library: LibraryLifecycle,
        retention: Retention,
        source: ManagedLibraryFile,
        temporary: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        std::fs::create_dir_all(temporary.path().join("libraries/fml")).unwrap();
        std::fs::create_dir(temporary.path().join("game")).unwrap();
        std::fs::write(temporary.path().join("libraries/fml/source.jar"), b"abc").unwrap();
        let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open(temporary.path()) else {
            panic!("isolated library admission");
        };
        let pin = library.admit().unwrap();
        let game = ScopedDirectory::from_admitted(
            pin.directory()
                .unwrap()
                .open_directory(&LeafName::new("game").unwrap())
                .unwrap(),
            pin.clone(),
        )
        .unwrap();
        let source = pin
            .managed_library()
            .unwrap()
            .observe_file(&PortableRelativePath::new_exact("libraries/fml/source.jar").unwrap())
            .unwrap()
            .unwrap();
        Fixture {
            _library: library,
            retention: Retention {
                work: PhysicalWorkOwner::isolated_for_test(),
                ..Retention::new(game)
            },
            source,
            temporary,
        }
    }

    fn revalidate(retention: &Retention, prepared: &Prepared) -> io::Result<()> {
        retention
            .work
            .try_run_inline_parallel(REVALIDATION, |workers| prepared.revalidate(workers))
            .unwrap()
    }

    fn lib_directory(retention: &Retention) -> Result<ScopedDirectory, LaunchError> {
        prepare_directory(retention, &retention.game, &LeafName::new("lib").unwrap())
    }

    fn copy(fixture: &Fixture, directory: &ScopedDirectory) -> Result<FileProof, LaunchError> {
        let (_sender, cancellation) = transfer_cancellation_channel();
        let file = prepare_file(
            || Ok(&fixture.source),
            directory,
            LeafName::new("required.jar").unwrap(),
            3,
            DIGEST,
            &fixture.retention,
            cancellation,
            SyncMode::Full,
        )?;
        check_files(directory, std::slice::from_ref(&file))
            .map_err(|_| LaunchError::PreparationFailed)?;
        Ok(file)
    }

    #[test]
    fn warm_target_reuse_keeps_the_original_source_guard_for_admission() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        drop(copy(&fixture, &directory).unwrap());
        let source = fixture.temporary.path().join("libraries/fml/source.jar");
        let preserved = fixture.temporary.path().join("libraries/fml/preserved.jar");
        std::fs::rename(&source, &preserved).unwrap();
        std::fs::write(&source, b"abc").unwrap();
        let warm = copy(&fixture, &directory).unwrap();
        let Fixture {
            _library,
            retention,
            source,
            temporary,
        } = fixture;
        let prepared = Prepared {
            directory,
            sources: vec![source],
            files: vec![warm],
        };
        let refused = revalidate(&retention, &prepared);
        let bytes = [
            std::fs::read(temporary.path().join("libraries/fml/source.jar")).unwrap(),
            std::fs::read(preserved).unwrap(),
            std::fs::read(temporary.path().join("game/lib/required.jar")).unwrap(),
        ];
        let pending = retention.has_pending();
        drop(prepared);
        drop(retention);
        drop(_library);
        drop(temporary);
        assert!(refused.is_err());
        assert!(bytes.iter().all(|bytes| bytes == b"abc"));
        assert!(!pending);
    }

    #[test]
    fn target_alias_after_hashing_is_refused_without_changing_the_file() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let file = copy(&fixture, &directory).unwrap();
        let target = fixture.temporary.path().join("game/lib/required.jar");
        let alias = fixture.temporary.path().join("game/lib/REQUIRED.JAR");
        std::fs::rename(&target, &alias).unwrap();
        let refused = check_files(&directory, &[file]);
        let bytes = std::fs::read(alias).unwrap();
        let pending = fixture.retention.has_pending();
        drop(directory);
        drop(fixture);
        assert!(refused.is_err());
        assert_eq!(bytes, b"abc");
        assert!(!pending);
    }

    #[test]
    fn missing_target_with_a_portable_alias_is_never_created() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let alias = fixture.temporary.path().join("game/lib/REQUIRED.JAR");
        std::fs::write(&alias, b"abc").unwrap();
        let refused = matches!(
            copy(&fixture, &directory),
            Err(LaunchError::PreparationFailed)
        );
        let listing = directory.entries(16).unwrap();
        let bytes = std::fs::read(alias).unwrap();
        let pending = fixture.retention.has_pending();
        drop(directory);
        drop(fixture);
        assert!(refused);
        assert!(
            listing
                .entries()
                .iter()
                .any(|entry| entry.name() == "REQUIRED.JAR")
        );
        assert!(
            !listing
                .entries()
                .iter()
                .any(|entry| entry.name() == "required.jar")
        );
        assert_eq!(bytes, b"abc");
        assert!(!pending);
    }

    #[test]
    fn preparation_observation_refuses_displaced_inputs_and_preserves_prior_errors() {
        for (source, cancelled) in [(false, false), (false, true), (true, false), (true, true)] {
            let fixture = fixture();
            let library = fixture._library.admit().unwrap().managed_library().unwrap();
            let directory = lib_directory(&fixture.retention).unwrap();
            drop(copy(&fixture, &directory).unwrap());
            let mut ran = false;
            let result = observe_preparation(&library, &fixture.retention.game, || {
                ran = true;
                if source {
                    fixture.source.revalidate().unwrap();
                    std::fs::rename(
                        fixture.temporary.path().join("libraries/fml/source.jar"),
                        fixture.temporary.path().join("libraries/fml/preserved.jar"),
                    )
                    .unwrap();
                    std::fs::write(
                        fixture.temporary.path().join("libraries/fml/source.jar"),
                        b"new",
                    )
                    .unwrap();
                } else {
                    directory.revalidate().unwrap();
                    std::fs::rename(
                        fixture.temporary.path().join("game/lib"),
                        fixture.temporary.path().join("game/preserved-lib"),
                    )
                    .unwrap();
                    std::fs::create_dir(fixture.temporary.path().join("game/lib")).unwrap();
                    std::fs::write(fixture.temporary.path().join("game/lib/user.jar"), b"user")
                        .unwrap();
                }
                if cancelled {
                    Err(LaunchError::Cancelled)
                } else {
                    Ok(())
                }
            });
            assert!(ran, "the preparation ran before its closing validation");
            assert_eq!(
                result,
                Err(if cancelled {
                    LaunchError::Cancelled
                } else {
                    LaunchError::PreparationFailed
                })
            );
            assert!(!fixture.retention.has_pending());
            if source {
                assert_eq!(
                    std::fs::read(fixture.temporary.path().join("libraries/fml/preserved.jar"))
                        .unwrap(),
                    b"abc"
                );
                assert_eq!(
                    std::fs::read(fixture.temporary.path().join("libraries/fml/source.jar"))
                        .unwrap(),
                    b"new"
                );
            } else {
                assert_eq!(
                    std::fs::read(
                        fixture
                            .temporary
                            .path()
                            .join("game/preserved-lib/required.jar")
                    )
                    .unwrap(),
                    b"abc"
                );
                assert_eq!(
                    std::fs::read(fixture.temporary.path().join("game/lib/user.jar")).unwrap(),
                    b"user"
                );
            }
        }
    }

    #[test]
    fn copy_and_reuse_preserve_sources_unrelated_files_and_published_identity() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let unrelated = fixture.temporary.path().join("game/lib/unrelated.jar");
        std::fs::write(&unrelated, b"user-owned bytes").unwrap();
        let first = copy(&fixture, &directory).unwrap();
        let second = copy(&fixture, &directory).unwrap();
        assert!(first.file.same_file(&second.file).unwrap());
        first.file.validate_revision(&first.revision).unwrap();
        assert!(!fixture.retention.has_pending());
        drop((first, second, directory));
        assert_eq!(
            std::fs::read(fixture.temporary.path().join("game/lib/required.jar")).unwrap(),
            b"abc"
        );
        assert_eq!(
            std::fs::read(fixture.temporary.path().join("libraries/fml/source.jar")).unwrap(),
            b"abc"
        );
        assert_eq!(std::fs::read(unrelated).unwrap(), b"user-owned bytes");
    }

    #[test]
    fn conflicting_or_linked_target_is_refused_without_overwrite() {
        for case in ["conflict", "symlink", "hardlink"] {
            if cfg!(not(unix)) && case != "conflict" {
                continue;
            }
            let fixture = fixture();
            let directory = lib_directory(&fixture.retention).unwrap();
            let outside = fixture.temporary.path().join("outside.jar");
            let target = fixture.temporary.path().join("game/lib/required.jar");
            let expected: &[u8] = if case == "conflict" { b"abd" } else { b"abc" };
            std::fs::write(&outside, expected).unwrap();
            match case {
                "conflict" => std::fs::copy(&outside, &target).map(drop).unwrap(),
                #[cfg(unix)]
                "symlink" => std::os::unix::fs::symlink(&outside, &target).unwrap(),
                _ => std::fs::hard_link(&outside, &target).unwrap(),
            }
            assert!(matches!(
                copy(&fixture, &directory),
                Err(LaunchError::PreparationFailed)
            ));
            assert_eq!(std::fs::read(&outside).unwrap(), expected);
            assert_eq!(std::fs::read(&target).unwrap(), expected);
            assert_eq!(
                std::fs::symlink_metadata(&target)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                case == "symlink"
            );
            assert_eq!(
                std::fs::read(fixture.temporary.path().join("libraries/fml/source.jar")).unwrap(),
                b"abc"
            );
            assert!(!fixture.retention.has_pending());
        }
    }

    #[test]
    fn cancellation_and_changed_source_do_not_publish_a_target() {
        for cancel in [true, false] {
            let fixture = fixture();
            let directory = lib_directory(&fixture.retention).unwrap();
            let (sender, cancellation) = transfer_cancellation_channel();
            if cancel {
                sender.cancel();
            } else {
                std::fs::write(
                    fixture.temporary.path().join("libraries/fml/source.jar"),
                    b"abd",
                )
                .unwrap();
            }
            let result = prepare_file(
                || Ok(&fixture.source),
                &directory,
                LeafName::new("required.jar").unwrap(),
                3,
                DIGEST,
                &fixture.retention,
                cancellation,
                SyncMode::Full,
            );
            if cancel {
                assert!(matches!(result, Err(LaunchError::Cancelled)));
            } else {
                assert!(matches!(result, Err(LaunchError::InstallUnavailable)));
            }
            assert!(
                !fixture
                    .temporary
                    .path()
                    .join("game/lib/required.jar")
                    .exists()
            );
            assert!(!fixture.retention.has_pending());
            assert!(fixture.retention.reconcile());
        }
    }

    #[test]
    fn published_capability_cannot_adopt_a_same_bytes_path_replacement() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let name = LeafName::new("required.jar").unwrap();
        let target = CreateOnlyTransferTarget::new(
            directory
                .capability()
                .admit_transient_destination(name.clone())
                .unwrap(),
            ManagedTransferAuthority::retain(Arc::new(directory.clone())),
        );
        let contract = TransferContract::authenticated_exact(
            NonZeroU64::new(3).unwrap(),
            ExpectedTransferDigests::sha1(DIGEST),
        )
        .unwrap();
        let (_sender, cancellation) = transfer_cancellation_channel();
        let TransferOutcome::Complete(verified) =
            fixture
                .source
                .copy_create_only(target, contract, cancellation)
        else {
            panic!("isolated source did not copy");
        };
        let TransferPublicationOutcome::Published { file, .. } = verified.publish_create_new()
        else {
            panic!("isolated copy did not publish");
        };
        let target = fixture.temporary.path().join("game/lib/required.jar");
        let preserved = fixture.temporary.path().join("game/lib/preserved.jar");
        std::fs::rename(&target, &preserved).unwrap();
        std::fs::write(&target, b"abc").unwrap();
        assert!(file_proof(&name, file, 3, DIGEST).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
        assert_eq!(std::fs::read(&preserved).unwrap(), b"abc");
        assert_eq!(
            std::fs::read(fixture.temporary.path().join("libraries/fml/source.jar")).unwrap(),
            b"abc"
        );
    }

    #[test]
    fn prepared_copy_rejects_same_bytes_replacement_before_spawn() {
        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let file = copy(&fixture, &directory).unwrap();
        let prepared = Prepared {
            directory,
            sources: vec![fixture.source],
            files: vec![file],
        };
        revalidate(&fixture.retention, &prepared).unwrap();
        let target = fixture.temporary.path().join("game/lib/required.jar");
        let preserved = fixture.temporary.path().join("game/lib/preserved.jar");
        std::fs::rename(&target, &preserved).unwrap();
        std::fs::write(&target, b"abc").unwrap();
        assert!(revalidate(&fixture.retention, &prepared).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
        assert_eq!(std::fs::read(&preserved).unwrap(), b"abc");
        assert!(!fixture.retention.has_pending());
    }

    #[tokio::test]
    async fn prepared_copy_proof_reserves_its_scratch_before_workers_and_waits() {
        use axial_resource::PhysicalWorkClass;
        use futures_util::FutureExt;

        let fixture = fixture();
        let directory = lib_directory(&fixture.retention).unwrap();
        let file = copy(&fixture, &directory).unwrap();
        let prepared = Prepared {
            directory,
            sources: vec![fixture.source],
            files: vec![file],
        };
        let work = &fixture.retention.work;
        let idle = work.snapshot(PhysicalWorkClass::Foreground);
        let scratch = work
            .try_reserve_scratch(idle.available_scratch_bytes - SCRATCH_BYTES + 1)
            .unwrap();
        let workers = work
            .admit(PhysicalWorkRequest::foreground_parallel(
                PhysicalIoClass::Read,
                0,
                idle.available_workers,
            ))
            .await
            .unwrap();
        let mut observed = Vec::new();
        {
            let waiting = work.admit(REVALIDATION);
            tokio::pin!(waiting);
            observed.push(waiting.as_mut().now_or_never().is_none());
            // Without its scratch the proof holds no worker.
            drop(workers);
            observed.push(waiting.as_mut().now_or_never().is_none());
            observed.push(
                work.snapshot(PhysicalWorkClass::Foreground)
                    .available_workers
                    == idle.available_workers,
            );
            drop(scratch);
            let admitted = waiting.as_mut().now_or_never().unwrap().unwrap();
            observed.push(
                admitted
                    .run_inline(|workers| prepared.revalidate(workers))
                    .is_ok(),
            );
        }
        assert_eq!(observed, [true, true, true, true]);
        assert_eq!(work.snapshot(PhysicalWorkClass::Foreground), idle);
        assert!(!fixture.retention.has_pending());
    }
}
