//! Makes one delivery ahead of Play, or reopens it. Play never runs the compiler.

use super::{
    Backend, Prepared, Revisions,
    receipts::{Answer, Receipt, Slot},
    refused, unchanged,
};
use crate::{
    install::artifacts::InventoryEvidence,
    launch::{
        compiler::{self, java_path},
        libraries::REVALIDATION,
        tool::{self, Stop, blocking},
    },
    tasks::CancellationToken,
};
use axial_minecraft::{
    launch::DownloadEntry,
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation},
    portable_path::PortableRelativePath,
};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// All inputs of one delivery together.
const MAX_INPUT_BYTES: u64 = 1 << 30;

/// Everything that one delivery is made from. An admitted installation names every path.
#[derive(Clone)]
pub(in super::super) struct Build {
    pub(super) op: ManagedLibraryOperation,
    pub(super) root: PathBuf,
    pub(super) backend: Backend,
    pub(super) java: u32,
    /// The client as its publisher signed it.
    pub(super) signed: PathBuf,
    pub(super) published: DownloadEntry,
    /// The client that the loader runs.
    pub(super) client: PathBuf,
    pub(super) patches: Vec<PathBuf>,
    pub(super) libraries: Vec<PathBuf>,
    /// FML finds these itself. They are not on the class path.
    pub(super) loader_libraries: Vec<PathBuf>,
    pub(super) mappings: Option<PathBuf>,
    pub(super) slot: Slot,
    /// Says that a game with these mods failed with the delivery.
    pub(super) failure: Slot,
}

/// The inputs as they were before the compiler ran.
pub(super) struct Inputs {
    files: Revisions,
    revisions: Vec<String>,
    request: Vec<u8>,
}

impl Build {
    pub(in super::super) fn key(&self) -> [u8; 32] {
        self.slot.inputs()
    }

    fn files(&self) -> BTreeSet<&Path> {
        self.libraries
            .iter()
            .chain(&self.loader_libraries)
            .chain(&self.patches)
            .chain(&self.mappings)
            .chain([&self.signed, &self.client])
            .map(PathBuf::as_path)
            .collect()
    }

    /// Looks at every input in the order of its path and keeps what `proof`
    /// makes of it. Each range closes its own validation window.
    fn observe<T: Send>(
        &self,
        proof: impl Fn(usize, &Path, &ManagedLibraryFile) -> io::Result<T> + Sync,
    ) -> io::Result<(Revisions, Vec<T>)> {
        let files: Vec<_> = self.files().into_iter().collect();
        #[cfg(test)]
        let owner = axial_resource::PhysicalWorkOwner::isolated_for_test();
        #[cfg(not(test))]
        let owner = process_physical_work();
        let observed = owner
            .try_run_inline_parallel(REVALIDATION, |workers| {
                workers
                    .run_ranges(files.len(), files.len().div_ceil(12).min(6), |range| {
                        self.op.observe_validated(|| {
                            let mut batch = self.op.file_batch();
                            // Count even shared ancestors. Larger sets use the ordinary cursor.
                            let mut handles = 640 * range.len() / files.len();
                            let mut observed = Vec::with_capacity(range.len());
                            for index in range {
                                let file = files[index];
                                let path = file.strip_prefix(&self.root).map_err(|_| refused())?;
                                let path =
                                    PortableRelativePath::from_path(path).map_err(|_| refused())?;
                                let (opened, revision) = batch.observe_input(path, &mut handles)?;
                                observed.push((revision, proof(index, file, &opened)?));
                            }
                            Ok(observed)
                        })?
                    })
                    .into_iter()
                    .collect::<io::Result<Vec<_>>>()
            })
            .map_err(|_| refused())??;
        let (revisions, proofs): (Vec<_>, Vec<_>) = observed.into_iter().flatten().unzip();
        Ok((revisions.into(), proofs))
    }

    /// The delivery of this receipt, while it and all its inputs are the files that they were.
    pub(super) fn reopen(&self, receipt: [u8; 32]) -> io::Result<Prepared> {
        self.op.validate_read_projection(&self.root)?;
        let receipt = self.op.observe_validated(|| {
            let receipt = Receipt::read(&self.op, receipt)?.ok_or_else(refused)?;
            receipt.artifact.open(&self.op, "jar")?;
            Ok::<_, io::Error>(receipt)
        })??;
        let (inputs, _) = self.observe(|index, _, file| {
            let known = receipt.inputs.get(index) == Some(&compiler::revision(file)?);
            known.then_some(()).ok_or_else(refused)
        })?;
        if inputs.len() != receipt.inputs.len() {
            return Err(refused());
        }
        Ok(Prepared {
            slot: self.slot.clone(),
            failure: self.failure.clone(),
            backend: self.backend,
            classpath: self
                .libraries
                .iter()
                .chain([&self.signed])
                .map(|path| java_path(path))
                .collect::<io::Result<_>>()?,
            inputs,
            artifact: receipt.artifact,
        })
    }

    pub(super) fn inspect(&self) -> io::Result<Inputs> {
        self.op.validate_read_projection(&self.root)?;
        let room = AtomicU64::new(MAX_INPUT_BYTES);
        let (files, proofs) = self.observe(|_, path, file| {
            let size = file.size();
            room.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |room| {
                room.checked_sub(size)
            })
            .map_err(|_| refused())?;
            if path == self.signed
                && (self.published.size != size as i64
                    || hex::encode(file.sha1_bounded(size)?) != self.published.sha1)
            {
                return Err(refused());
            }
            let sha256 = hex::encode(file.sha256_bounded(size)?);
            Ok((compiler::revision(file)?, (path.to_owned(), sha256)))
        })?;
        let (revisions, digests): (Vec<_>, BTreeMap<_, _>) = proofs.into_iter().unzip();
        let file = |path: &PathBuf| {
            Ok::<_, io::Error>(json!({ "path": java_path(path)?, "sha256": digests[path] }))
        };
        let all = |paths: &[PathBuf]| paths.iter().map(file).collect::<io::Result<Vec<_>>>();
        let libraries = [all(&self.libraries)?, all(&self.loader_libraries)?].concat();
        let request = json!({
            "java": self.java,
            "client": file(&self.client)?,
            "patches": all(&self.patches)?,
            "libraries": libraries,
            "mappings": self.mappings.as_ref().map(file).transpose()?,
        });
        Ok(Inputs {
            files,
            revisions,
            request: serde_json::to_vec(&request)?,
        })
    }

    /// Keeps what the compiler printed, if its inputs are still the same files.
    pub(super) fn keep(&self, inputs: Inputs, frame: &[u8]) -> io::Result<()> {
        let jar = compiler::printed(frame)?;
        unchanged(&self.op, &inputs.files)?;
        let receipt = Receipt::publish(&self.op, compiler::digest(), jar, inputs.revisions)?;
        self.slot.put(Answer::Receipt(receipt))
    }

    /// Optional work ahead of Play. It ends early once `stop` holds.
    pub(in super::super) async fn run(
        self,
        inventory: Arc<InventoryEvidence>,
        java: &Path,
        cancel: &CancellationToken,
        stop: &Stop,
    ) -> io::Result<()> {
        let request = PhysicalWorkRequest::background(PhysicalIoClass::Heavy, 192 << 20);
        let work = process_physical_work();
        let admission = tokio::select! {
            () = cancel.cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            admission = work.admit(request) => admission.map_err(io::Error::other)?,
        };
        let request = self
            .root
            .join(ManagedLibraryOperation::WORKSPACE)
            .join("request.json");
        let mut command = compiler::command(java, &self.root, 1536, &[])?;
        command
            .args(["deliver", self.backend.name()])
            .arg(java_path(&request)?);
        let (build, inputs, workspace) = admission
            .run_parallel(move |_, workers| {
                let inputs = self.inspect()?;
                // After the inspection, so that it proves the files that it saw.
                inventory.revalidate(&workers).map_err(|_| refused())?;
                let workspace = self.op.workspace()?;
                fs::write(request, &inputs.request)?;
                Ok::<_, io::Error>((self, inputs, workspace))
            })
            .await
            .map_err(io::Error::other)??;
        let frame = tool::run(command, Duration::from_secs(90), stop).await;
        blocking(move || {
            workspace.clear()?;
            build.keep(inputs, &frame?)
        })
        .await
    }
}
