use super::assets::{ASSET_TREE_IO_SCRATCH_BYTES, AssetObjectDownloadJob};
use super::model::{DownloadError, SelectedDownloadArtifactKind as DownloadKind};
use super::transfer::AuthenticatedSelectedArtifactSource;
use crate::known_good::{MAX_TIER2_AGGREGATE_BYTES, MAX_TIER2_ARTIFACT_BYTES};
use crate::loaders::types::LoaderError;
use crate::managed::blocking::ManagedBlockingWorkers;
use crate::managed::component::lifecycle::{AssetStage, RetainedComponentPublicationSource};
use crate::managed::component::source_spool::{
    RetainedComponentSourceAllocation, RetainedComponentSourceSpool,
};
use crate::managed::component::table::{
    COMPONENT_TABLE_ROWS_PER_SHARD, ManagedComponentArtifactKind as ArtifactKind,
};
use crate::managed::fs::{ManagedDir, ManagedTreeSnapshot};
use crate::portable_path::{PortablePathKey, PortableRelativePath};
use axial_resource::{
    PhysicalIoClass, PhysicalScratchPermit, PhysicalWorkRequest, process_physical_work,
};
#[cfg(test)]
use sha1::{Digest as _, Sha1};
use std::collections::BTreeMap;
use std::io::{self, Cursor};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const ASSET_SOURCE_BUDGET_UNIT_BYTES: u64 = 1 << 20;
const ASSET_SOURCE_BUDGET_UNITS: u32 =
    (MAX_TIER2_ARTIFACT_BYTES / ASSET_SOURCE_BUDGET_UNIT_BYTES) as u32;

#[derive(Clone)]
pub(crate) struct AssetSourcePool {
    pub(super) root: Option<ManagedDir>,
    pub(super) checkpoints: super::checkpoints::Checkpoints,
    acquisition_permits: Arc<Semaphore>,
    spool: Arc<RetainedComponentSourceSpool>,
    workers: ManagedBlockingWorkers,
}

pub(super) struct AssetSourceScratchPermit {
    _local: OwnedSemaphorePermit,
    _global: Option<PhysicalScratchPermit>,
}

pub(crate) struct RetainedAssetComponentSource {
    allocation: RetainedComponentSourceAllocation,
    relative_path: PortableRelativePath,
    observed_size: u64,
    observed_sha1: [u8; 20],
    kind: ArtifactKind,
}

#[derive(Default)]
pub(crate) struct RetainedAssetSourceSet {
    pub(super) stage: Option<Arc<AssetStage>>,
    sources: BTreeMap<PortablePathKey, RetainedAssetComponentSource>,
    retained_bytes: u64,
}

impl AssetSourcePool {
    pub(crate) fn new_with_workers(workers: ManagedBlockingWorkers) -> Result<Self, DownloadError> {
        Ok(Self {
            root: None,
            checkpoints: Default::default(),
            acquisition_permits: Arc::new(Semaphore::new(ASSET_SOURCE_BUDGET_UNITS as usize)),
            spool: RetainedComponentSourceSpool::new(MAX_TIER2_AGGREGATE_BYTES)?,
            workers,
        })
    }

    pub(super) fn ensure_active(&self) -> Result<(), DownloadError> {
        self.workers.ensure_active().map_err(DownloadError::from)
    }

    #[cfg(test)]
    fn available_bytes(&self) -> u64 {
        self.acquisition_permits.available_permits() as u64 * ASSET_SOURCE_BUDGET_UNIT_BYTES
    }

    #[cfg(test)]
    fn retained_available_bytes(&self) -> u64 {
        self.spool.available_bytes()
    }

    pub(super) async fn reserve(
        &self,
        expected_size: u64,
    ) -> Result<AssetSourceScratchPermit, DownloadError> {
        self.ensure_active()?;
        if expected_size > MAX_TIER2_ARTIFACT_BYTES {
            return Err(asset_source_integrity_error(
                "exceeds the bounded scratch limit",
            ));
        }
        let units = expected_size.div_ceil(ASSET_SOURCE_BUDGET_UNIT_BYTES) as u32;
        let local = Arc::clone(&self.acquisition_permits)
            .acquire_many_owned(units)
            .await
            .map_err(|_| asset_source_integrity_error("scratch budget is closed"))?;
        let global = process_physical_work()
            .reserve_scratch(expected_size)
            .await
            .map_err(|_| asset_source_integrity_error("process scratch budget is closed"))?;
        Ok(AssetSourceScratchPermit {
            _local: local,
            _global: global,
        })
    }

    pub(super) async fn prepare_tree(
        &self,
        jobs: &[AssetObjectDownloadJob],
        index_path: &PortableRelativePath,
        index: &AuthenticatedSelectedArtifactSource,
    ) -> Result<Option<Arc<AssetStage>>, DownloadError> {
        let Some(root) = self.root.clone() else {
            return Ok(None);
        };
        if jobs.len() < COMPONENT_TABLE_ROWS_PER_SHARD
            || jobs.iter().any(|job| {
                job.expected_size > MAX_TIER2_ARTIFACT_BYTES - ASSET_TREE_IO_SCRATCH_BYTES
            })
        {
            return Ok(None);
        }
        let objects = jobs.iter().map(|job| {
            (
                job.relative_path.clone(),
                job.expected_size,
                job.expected_sha1,
            )
        });
        let index = (
            index_path.clone(),
            index.observed_size(),
            index.observed_sha1(),
        );
        let expected = ManagedTreeSnapshot::assets(objects.chain([index]))
            .map_err(|_| asset_source_integrity_error("invalid layout"))?;
        // An unavailable or incompatible partial cache falls back to ordinary repair.
        let open = move |_| AssetStage::open(&root, &expected).ok().flatten();
        let request =
            PhysicalWorkRequest::background(PhysicalIoClass::Write, ASSET_TREE_IO_SCRATCH_BYTES);
        Ok(self
            .workers
            .run_physical(request, open)
            .await?
            .map(Arc::new))
    }

    pub(super) async fn retain(
        &self,
        stage: Option<Arc<AssetStage>>,
        source: &AuthenticatedSelectedArtifactSource,
        path: PortableRelativePath,
        permit: Option<AssetSourceScratchPermit>,
    ) -> Result<Option<RetainedAssetComponentSource>, DownloadError> {
        let kind = match (source.kind(), permit.is_some()) {
            (DownloadKind::AssetIndex, false) => ArtifactKind::AssetIndex,
            (DownloadKind::AssetObject, true) => ArtifactKind::AssetObject,
            _ => return Err(asset_source_integrity_error("kind is invalid")),
        };
        let bytes = source.shared_bytes();
        let digest = source.observed_sha1();
        if let Some(stage) = stage {
            // Object admission reserved its input and import buffer together.
            let scratch = if permit.is_some() {
                0
            } else {
                ASSET_TREE_IO_SCRATCH_BYTES
            };
            let work = process_physical_work();
            let request = if stage.parallel && !work.under_pressure() && work.activity().count == 0
            {
                PhysicalWorkRequest::foreground(PhysicalIoClass::Write, scratch)
            } else {
                PhysicalWorkRequest::background(PhysicalIoClass::Write, scratch)
            };
            self.workers
                .run_physical(request, move |cancellation| {
                    let _permit = permit;
                    cancellation.check_io()?;
                    stage.write(&path, bytes, digest)
                })
                .await?
                .map_err(super::assets::managed_asset_error)?;
            return Ok(None);
        }
        self.retain_bytes(bytes, digest, path, kind, permit)
            .await
            .map(Some)
    }

    async fn retain_bytes(
        &self,
        bytes: bytes::Bytes,
        observed_sha1: [u8; 20],
        relative_path: PortableRelativePath,
        kind: ArtifactKind,
        permit: Option<AssetSourceScratchPermit>,
    ) -> Result<RetainedAssetComponentSource, DownloadError> {
        let observed_size = bytes.len() as u64;
        let spool = Arc::clone(&self.spool);
        let allocation = self
            .workers
            .run(move |cancellation| {
                let allocation = spool.append_authenticated(
                    Cursor::new(bytes),
                    observed_size,
                    observed_sha1,
                    &cancellation,
                );
                drop(permit);
                allocation
            })
            .await??;
        Ok(RetainedAssetComponentSource {
            allocation,
            relative_path,
            observed_size,
            observed_sha1,
            kind,
        })
    }

    #[cfg(test)]
    pub(crate) async fn retain_authenticated_local_bytes(
        &self,
        relative_path: PortableRelativePath,
        kind: ArtifactKind,
        bytes: Vec<u8>,
    ) -> Result<RetainedAssetComponentSource, DownloadError> {
        if !matches!(kind, ArtifactKind::AssetIndex | ArtifactKind::AssetObject) {
            return Err(asset_source_integrity_error("kind is invalid"));
        }
        let observed_size = u64::try_from(bytes.len())
            .map_err(|_| asset_source_integrity_error("size exceeds the platform bound"))?;
        let observed_sha1 = Sha1::digest(&bytes).into();
        let permit = self.reserve(observed_size).await?;
        self.retain_bytes(
            bytes.into(),
            observed_sha1,
            relative_path,
            kind,
            Some(permit),
        )
        .await
    }
}

impl RetainedAssetSourceSet {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn insert(
        &mut self,
        source: RetainedAssetComponentSource,
    ) -> Result<(), DownloadError> {
        let portable = source.relative_path.key();
        if self.sources.contains_key(&portable) {
            return Err(asset_source_integrity_error(
                "duplicates a retained source identity",
            ));
        }
        let retained_bytes = self
            .retained_bytes
            .checked_add(source.observed_size)
            .filter(|bytes| *bytes <= MAX_TIER2_AGGREGATE_BYTES)
            .ok_or_else(|| asset_source_integrity_error("exceeds the retained aggregate limit"))?;
        self.sources.insert(portable, source);
        self.retained_bytes = retained_bytes;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.sources.len()
    }

    pub(crate) fn retained_replay(&self) -> Vec<RetainedAssetComponentSource> {
        self.sources
            .values()
            .map(|source| RetainedAssetComponentSource {
                allocation: source.allocation.retained_replay(),
                relative_path: source.relative_path.clone(),
                observed_size: source.observed_size,
                observed_sha1: source.observed_sha1,
                kind: source.kind,
            })
            .collect()
    }
}

impl RetainedComponentPublicationSource for RetainedAssetComponentSource {
    fn relative_path(&self) -> &PortableRelativePath {
        &self.relative_path
    }

    fn kind(&self) -> ArtifactKind {
        self.kind
    }

    fn observed_size(&self) -> u64 {
        self.observed_size
    }

    fn observed_sha1(&self) -> [u8; 20] {
        self.observed_sha1
    }

    fn into_reader(self) -> Result<impl io::Read + io::Seek, LoaderError> {
        self.allocation
            .into_reader()
            .map_err(|error| LoaderError::Io(io::Error::other(error)))
    }
}

fn asset_source_integrity_error(message: &str) -> DownloadError {
    DownloadError::Integrity(format!("asset source {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::blocking::{ManagedBlockingCheckpoint, ManagedBlockingWorkers};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn cancellation_drain_joins_blocked_asset_spool_and_restores_budgets() {
        let (entered_tx, entered_rx) = oneshot::channel();
        let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let exited = Arc::new(AtomicUsize::new(0));
        let hook_release = Arc::clone(&release);
        let hook_exited = Arc::clone(&exited);
        let workers =
            ManagedBlockingWorkers::new_with_checkpoint_hook(Arc::new(move |checkpoint| {
                if checkpoint != ManagedBlockingCheckpoint::SourceSpool {
                    return;
                }
                let Some(entered) = entered_tx.lock().expect("asset spool entered lock").take()
                else {
                    return;
                };
                let _ = entered.send(());
                let (lock, condition) = &*hook_release;
                let released = lock.lock().expect("asset spool gate lock");
                drop(
                    condition
                        .wait_while(released, |released| !*released)
                        .expect("asset spool gate wait"),
                );
                hook_exited.fetch_add(1, Ordering::Release);
            }));
        let pool = AssetSourcePool::new_with_workers(workers.clone()).expect("asset source pool");
        let pool_for_task = pool.clone();
        let task = tokio::spawn(async move {
            pool_for_task
                .retain_authenticated_local_bytes(
                    PortableRelativePath::new("objects/aa/aa01").expect("asset path"),
                    ArtifactKind::AssetObject,
                    b"blocked asset spool".to_vec(),
                )
                .await
        });

        entered_rx.await.expect("asset spool worker entered");
        assert!(pool.available_bytes() < MAX_TIER2_ARTIFACT_BYTES);
        assert!(pool.retained_available_bytes() < MAX_TIER2_AGGREGATE_BYTES);
        workers.cancel();
        task.abort();
        let _ = task.await;
        let mut drain = Box::pin(workers.drain());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), &mut drain)
                .await
                .is_err()
        );

        let (lock, condition) = &*release;
        *lock.lock().expect("asset spool release lock") = true;
        condition.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(1), drain)
            .await
            .expect("asset spool worker must acknowledge cancellation");
        assert_eq!(exited.load(Ordering::Acquire), 1);
        assert_eq!(pool.available_bytes(), MAX_TIER2_ARTIFACT_BYTES);
        assert_eq!(pool.retained_available_bytes(), MAX_TIER2_AGGREGATE_BYTES);
    }
}
