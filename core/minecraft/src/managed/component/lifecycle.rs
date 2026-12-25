#[cfg(test)]
use crate::known_good::PendingKnownGoodInstallAuthority;
use crate::known_good::{
    KnownGoodArtifactKind, KnownGoodIntegrity, KnownGoodRoot, ManagedComponentProjection,
    ManagedKnownGoodComponent,
};
use crate::loaders::types::LoaderError;
#[cfg(test)]
use crate::managed::component::effects::plan_component_canonical_path;
use crate::managed::component::effects::{
    ComponentCanonicalObservation, ComponentCanonicalParents, ComponentEffectsError,
    ComponentExecutionResult, ComponentIntentCandidate, ComponentIntentPublicationRecovery,
    ComponentIntentPublishFailure, ComponentLane, ComponentPreparedCanonicalAuthority,
    ComponentPriorRecoveryRetryResult, ComponentRecoveryRequired, ComponentRecoveryRetryResult,
    ComponentSettledOutcome, ComponentSettlementClassification, ComponentSettlementEvidence,
    ComponentSettlementResult, ComponentStartupRecoveryResult, classify_retained_settlement,
    component_slot_name, execute_component_intent, has_retained_settlement,
    recover_component_intent_publication, recover_component_transaction, retry_component_recovery,
    retry_component_settlement, retry_prior_component_recovery, settle_component_transaction,
};
use crate::managed::component::publication::component_retains_settlement;
use crate::managed::component::spool::{ComponentTableSpool, ComponentTableSpoolError};
use crate::managed::component::table::{
    COMPONENT_TABLE_ROWS_PER_SHARD, ComponentIntentManifest, ComponentTableBuilder,
    ComponentTableError, ComponentTableRow, ComponentTableSummary, ManagedComponentArtifactKind,
    ManagedComponentKind,
};
use crate::managed::fault::{self, Fault};
use crate::managed::fs::{ManagedDir, ManagedFileIdentity, ManagedPassiveFileRevision};
use crate::managed::fs::{ManagedPersistentFile, ManagedTreeSnapshot};
use crate::managed::publication::{
    ManagedPublicationError, ManagedRootPublicationLease, run_publication_blocking,
};
use crate::portable_path::PortableRelativePath;
use futures_util::StreamExt as _;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Seek};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const COMPONENT_RETRY_INITIAL_DELAY: Duration = Duration::from_millis(25);
const COMPONENT_RETRY_MAXIMUM_DELAY: Duration = Duration::from_secs(1);
/// A version bundle surfaces an unsettled publication to its install owner after this many
/// attempts instead of retrying in the background indefinitely.
const BOUNDED_COMPONENT_ATTEMPTS: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComponentPublicationSourceIdentity {
    relative_path: PortableRelativePath,
    kind: ManagedComponentArtifactKind,
    size: u64,
    sha1: [u8; 20],
}

pub(crate) struct StagedComponentPublicationSource {
    source: ComponentPublicationSourceIdentity,
    file: ManagedFileIdentity,
}

pub(crate) trait RetainedComponentPublicationSource: Send + Sized {
    fn relative_path(&self) -> &PortableRelativePath;
    fn kind(&self) -> ManagedComponentArtifactKind;
    fn observed_size(&self) -> u64;
    fn observed_sha1(&self) -> [u8; 20];

    fn requires_exact_prior(&self) -> bool {
        false
    }

    fn into_reader(self) -> Result<impl Read + Seek, LoaderError>;

    fn stage_create_new(
        self,
        bucket: &ManagedDir,
        slot: &str,
    ) -> Result<StagedComponentPublicationSource, LoaderError> {
        let identity = ComponentPublicationSourceIdentity::new(
            self.relative_path().clone(),
            self.kind(),
            self.observed_size(),
            self.observed_sha1(),
        );
        let file = bucket.import_authenticated_create_new(
            slot,
            std::io::BufReader::with_capacity(64 << 10, self.into_reader()?),
            identity.size,
            identity.sha1,
        )?;
        Ok(StagedComponentPublicationSource::new(identity, file))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrepareComponentIntentError {
    #[error("authenticated component projection is invalid")]
    Projection,
    #[error("retained component sources do not match the authenticated projection")]
    SourceSet,
    #[error("managed component projection changed before no-effect settlement")]
    CanonicalChanged,
    #[error("managed component table summaries disagree")]
    TableSummary,
    #[error(transparent)]
    Effects(#[from] ComponentEffectsError),
    #[error(transparent)]
    Table(#[from] ComponentTableError),
    #[error(transparent)]
    Spool(#[from] ComponentTableSpoolError),
    #[error(transparent)]
    Filesystem(#[from] LoaderError),
    #[error(transparent)]
    Publication(#[from] ManagedPublicationError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ComponentLifecycleError {
    #[error(transparent)]
    Prepare(#[from] PrepareComponentIntentError),
    #[error("managed component intent failed before canonical effects")]
    BeforeEffects(#[source] ComponentEffectsError),
    /// The lane still holds another owner's transaction or unacknowledged settlement.
    #[error("managed component lane holds an unacknowledged settlement")]
    UnacknowledgedSettlement,
    #[error("managed component publication remains indeterminate")]
    Indeterminate(ComponentPublicationRecovery),
}

/// Exclusive authority over an unsettled component publication; retrying resumes the
/// retained progress with a fresh attempt budget.
#[must_use = "dropping recovery releases the exclusive publication authority"]
pub(crate) struct ComponentPublicationRecovery {
    progress: ComponentProgress,
    prior: bool,
}

pub(crate) enum ComponentDriven {
    NoTransaction(ManagedRootPublicationLease),
    Settled(ComponentSettledOutcome),
}

impl std::fmt::Debug for ComponentPublicationRecovery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComponentPublicationRecovery")
            .field("prior", &self.prior)
            .finish_non_exhaustive()
    }
}

impl ComponentPublicationRecovery {
    pub(crate) async fn retry(self) -> Result<ComponentDriven, ComponentLifecycleError> {
        drive_component(
            self.progress,
            self.prior,
            &mut ComponentRetryBackoff::bounded(),
        )
        .await
    }
}

impl ComponentPublicationSourceIdentity {
    pub(crate) fn new(
        relative_path: PortableRelativePath,
        kind: ManagedComponentArtifactKind,
        size: u64,
        sha1: [u8; 20],
    ) -> Self {
        Self {
            relative_path,
            kind,
            size,
            sha1,
        }
    }

    fn matches(
        &self,
        relative_path: &PortableRelativePath,
        kind: ManagedComponentArtifactKind,
        size: u64,
        sha1: [u8; 20],
    ) -> bool {
        self.relative_path == *relative_path
            && self.kind == kind
            && self.size == size
            && self.sha1 == sha1
    }
}

impl StagedComponentPublicationSource {
    pub(crate) fn new(
        source: ComponentPublicationSourceIdentity,
        file: ManagedFileIdentity,
    ) -> Self {
        Self { source, file }
    }

    pub(crate) fn matches(
        &self,
        relative_path: &PortableRelativePath,
        kind: ManagedComponentArtifactKind,
        size: u64,
        sha1: [u8; 20],
    ) -> bool {
        self.source.matches(relative_path, kind, size, sha1)
    }

    fn passive_revision(&self) -> Result<ManagedPassiveFileRevision, LoaderError> {
        self.file.passive_revision()
    }
}

#[derive(Debug, Eq, PartialEq)]
struct ComponentProjectionRow {
    inventory_ordinal: u32,
    path: PortableRelativePath,
    kind: ManagedComponentArtifactKind,
    size: u64,
    sha1: [u8; 20],
}

pub(crate) struct ManagedComponentCommittedReceipt {
    lease: ManagedRootPublicationLease,
}

pub(crate) enum ManagedComponentLifecycleOutcome {
    Committed(ManagedComponentCommittedReceipt),
    RolledBack,
}

impl ManagedComponentCommittedReceipt {
    pub(crate) fn into_lease(self) -> ManagedRootPublicationLease {
        self.lease
    }
}

/// One resumable private tree per library. A cancelled download can leave
/// authenticated files here, but it never exposes an incomplete assets directory.
pub(crate) struct AssetStage {
    pub(crate) parallel: bool,
    parent: ManagedDir,
    tree: ManagedDir,
    lock: ManagedPersistentFile,
    resumed: ManagedTreeSnapshot,
    open: Mutex<OpenObjects>,
}

/// Every directory that writers hold open below the tree. Windows moves a directory
/// only while nothing below it is open, so publication drops all of them first.
#[derive(Default)]
struct OpenObjects {
    root: Option<ManagedDir>,
    buckets: BTreeMap<String, ManagedDir>,
}

impl AssetStage {
    pub(crate) fn open(
        root: &ManagedDir,
        expected: &ManagedTreeSnapshot,
    ) -> Result<Option<Self>, LoaderError> {
        if root.has_portably_exact_child_name("assets")? {
            return Ok(None);
        }
        let parent = root.open_or_create_child("cache")?;
        let lock = parent.open_or_create_persistent_file("assets.lock")?;
        if !lock.try_lock_exclusive()? {
            return Ok(None);
        }
        let tree = parent.open_or_create_child("assets")?;
        let resumed = tree.asset_snapshot(expected)?;
        if !resumed.is_subset_of(expected) {
            return Ok(None);
        }
        // A crash can leave complete bytes in an in-place slot before its barrier.
        #[cfg(unix)]
        for path in resumed.files().keys() {
            tree.sync_staged_file(path)?;
        }
        tree.open_or_create_child("objects")?;
        Ok(Some(Self {
            parallel: std::thread::available_parallelism().is_ok_and(|n| n.get() > 4),
            parent,
            tree,
            lock,
            resumed,
            open: Mutex::default(),
        }))
    }

    fn open_objects(&self) -> std::sync::MutexGuard<'_, OpenObjects> {
        self.open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// One writer at a time looks for its bucket. Assets arrive sorted, so several
    /// need the same new one, and its name stays reserved until it is confirmed.
    fn bucket(&self, prefix: &str) -> Result<ManagedDir, LoaderError> {
        let mut open = self.open_objects();
        if let Some(bucket) = open.buckets.get(prefix) {
            return Ok(bucket.clone());
        }
        let objects = match &open.root {
            Some(root) => root.clone(),
            None => open.root.insert(self.tree.open_child("objects")?).clone(),
        };
        let bucket = objects.stage_bucket(prefix)?;
        if open.buckets.len() == 8 {
            open.buckets.clear();
        }
        open.buckets.insert(prefix.to_owned(), bucket.clone());
        Ok(bucket)
    }

    pub(crate) fn available_bytes(&self) -> Option<u64> {
        self.tree.available_bytes()
    }

    pub(crate) fn contains(&self, path: &PortableRelativePath) -> bool {
        self.resumed.files().contains_key(path)
    }

    pub(crate) fn write(
        &self,
        path: &PortableRelativePath,
        bytes: bytes::Bytes,
        sha1: [u8; 20],
    ) -> Result<(), LoaderError> {
        self.tree.batch_validated(
            || {
                let (parent, name) = match path
                    .as_str()
                    .strip_prefix("objects/")
                    .and_then(|path| path.split_once('/'))
                {
                    Some((prefix, name)) => (self.bucket(prefix)?, name.to_owned()),
                    None => self.tree.open_or_create_relative_parent(path)?,
                };
                let size = bytes.len() as u64;
                let source = std::io::Cursor::new(bytes);
                parent.import_authenticated_create_new(&name, source, size, sha1)?;
                Ok(())
            },
            |error| error,
        )
    }

    pub(crate) async fn publish(
        self: Arc<Self>,
        lease: ManagedRootPublicationLease,
        projection: ManagedComponentProjection<'_>,
    ) -> Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError> {
        *self.open_objects() = OpenObjects::default();
        let component = ManagedComponentKind::Assets;
        let lease = settle_prior_component_transaction(lease, component).await?;
        let rows = projection_rows(component, &projection)?;
        let lease = run_publication_blocking(move || {
            lease.revalidate()?;
            self.lock.revalidate()?;
            let expected = ManagedTreeSnapshot::assets(
                rows.into_iter().map(|row| (row.path, row.size, row.sha1)),
            )?;
            if self.tree.asset_snapshot(&expected)? != expected {
                return Err(PrepareComponentIntentError::CanonicalChanged);
            }
            // Flush each containing directory once, after all file writers have joined.
            let objects = self.tree.open_child("objects")?;
            for dir in expected.directories().iter().rev() {
                let parent = match dir.as_str().strip_prefix("objects/") {
                    Some(prefix) => objects.open_child(prefix)?,
                    None => self.tree.open_child(dir.as_str())?,
                };
                parent.sync_with(self.tree.before_sync())?;
            }
            drop(objects);
            self.tree.sync()?;
            lease.revalidate()?;
            self.lock.revalidate()?;
            if lease.root().has_portably_exact_child_name("assets")? {
                return Err(PrepareComponentIntentError::CanonicalChanged);
            }
            let moved = self
                .parent
                .move_child_guarded_no_replace("assets", self.tree.clone(), lease.root(), "assets")
                .map_err(|_| std::io::Error::other("the assets could not be moved into place"))
                .map_err(LoaderError::from)?;
            if moved.asset_snapshot(&expected)? != expected {
                return Err(PrepareComponentIntentError::CanonicalChanged);
            }
            lease.revalidate()?;
            Ok::<_, PrepareComponentIntentError>(lease)
        })
        .await
        .map_err(PrepareComponentIntentError::from)??;
        Ok(ManagedComponentLifecycleOutcome::Committed(
            ManagedComponentCommittedReceipt { lease },
        ))
    }
}

struct SparseSourceCounts {
    required: usize,
    supplied_exact: usize,
}

struct PlannedComponentProjection {
    table_rows: Vec<ComponentTableRow>,
    authority: Vec<ComponentPreparedCanonicalAuthority>,
    all_exact: bool,
}

struct ComponentRetryBackoff {
    delay: Duration,
    remaining_retries: Option<usize>,
}

enum ComponentProgress {
    Intent(Box<ComponentIntentCandidate>),
    IntentRecovery(ComponentIntentPublishFailure),
    Execution(ComponentExecutionResult),
    Recovery(ComponentRecoveryRequired),
    Settlement(ComponentSettlementResult),
}

impl ComponentRetryBackoff {
    fn unbounded() -> Self {
        Self {
            delay: COMPONENT_RETRY_INITIAL_DELAY,
            remaining_retries: None,
        }
    }

    fn bounded() -> Self {
        Self {
            delay: COMPONENT_RETRY_INITIAL_DELAY,
            remaining_retries: Some(BOUNDED_COMPONENT_ATTEMPTS - 1),
        }
    }

    fn for_component(component: ManagedComponentKind) -> Self {
        if component_retains_settlement(component) {
            Self::bounded()
        } else {
            Self::unbounded()
        }
    }

    /// Waits before the next attempt, or reports that the attempt budget is spent.
    async fn wait(&mut self) -> bool {
        if let Some(remaining) = self.remaining_retries.as_mut() {
            let Some(next) = remaining.checked_sub(1) else {
                return false;
            };
            *remaining = next;
        }
        tokio::time::sleep(self.delay).await;
        self.delay = self
            .delay
            .saturating_mul(2)
            .min(COMPONENT_RETRY_MAXIMUM_DELAY);
        true
    }
}

#[cfg(test)]
async fn publish_managed_component<S>(
    lease: ManagedRootPublicationLease,
    authority: &PendingKnownGoodInstallAuthority,
    component: ManagedComponentKind,
    sources: Vec<S>,
) -> Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    let projection = authority
        .component_projection(component_projection_contract(component))
        .map_err(|_| PrepareComponentIntentError::Projection)?;
    publish_managed_component_effect(lease, projection, component, sources).await
}

pub(crate) async fn publish_managed_component_effect<S>(
    lease: ManagedRootPublicationLease,
    projection: ManagedComponentProjection<'_>,
    component: ManagedComponentKind,
    sources: Vec<S>,
) -> Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    publish_component(lease, projection, component, None, sources).await
}

/// Publishes a version bundle for `activation_contract`, leaving its settlement retained for
/// the install record to classify and acknowledge.
pub(crate) async fn publish_version_bundle_component<S>(
    lease: ManagedRootPublicationLease,
    projection: ManagedComponentProjection<'_>,
    activation_contract: [u8; 32],
    sources: Vec<S>,
) -> Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    publish_component(
        lease,
        projection,
        ManagedComponentKind::VersionBundle,
        Some(activation_contract),
        sources,
    )
    .await
}

async fn publish_component<S>(
    lease: ManagedRootPublicationLease,
    projection: ManagedComponentProjection<'_>,
    component: ManagedComponentKind,
    activation_contract: Option<[u8; 32]>,
    sources: Vec<S>,
) -> Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    let retained = component_retains_settlement(component);
    if retained != activation_contract.is_some() {
        return Err(PrepareComponentIntentError::Projection.into());
    }
    let lease = match settle_prior_component_transaction(lease, component).await {
        Ok(lease) => lease,
        // A prior owner's unsettled transaction stays for its own durable classification.
        Err(ComponentLifecycleError::Indeterminate(_)) if retained => {
            return Err(ComponentLifecycleError::UnacknowledgedSettlement);
        }
        Err(error) => return Err(error),
    };
    let lease = if retained {
        refuse_retained_settlement(lease, component).await?
    } else {
        lease
    };
    let (lease, planned, sources, source_counts) =
        plan_component_publication(lease, projection, component, sources).await?;
    // A retained settlement is the install record's witness, so even an exact projection
    // publishes one.
    if planned.all_exact && !retained {
        if source_counts.required != 0 || sources.len() != source_counts.supplied_exact {
            return Err(PrepareComponentIntentError::SourceSet.into());
        }
        drop(sources);
        fault::hit(lease.root().path(), Fault::ExactBeforeFinalValidation);
        let lease =
            revalidate_exact_component_projection(lease, component, planned.table_rows).await?;
        return Ok(ManagedComponentLifecycleOutcome::Committed(
            ManagedComponentCommittedReceipt { lease },
        ));
    }
    let candidate = prepare_component_intent_from_plan(
        lease,
        component,
        activation_contract,
        planned.table_rows,
        planned.authority,
        sources,
        source_counts,
    )
    .await?;
    let driven = drive_component(
        ComponentProgress::Intent(Box::new(candidate)),
        false,
        &mut ComponentRetryBackoff::for_component(component),
    )
    .await?;
    Ok(lifecycle_outcome(driven))
}

pub(crate) fn lifecycle_outcome(driven: ComponentDriven) -> ManagedComponentLifecycleOutcome {
    match driven {
        ComponentDriven::NoTransaction(lease)
        | ComponentDriven::Settled(ComponentSettledOutcome::Committed(lease)) => {
            ManagedComponentLifecycleOutcome::Committed(ManagedComponentCommittedReceipt { lease })
        }
        ComponentDriven::Settled(ComponentSettledOutcome::RolledBack { .. }) => {
            ManagedComponentLifecycleOutcome::RolledBack
        }
    }
}

async fn refuse_retained_settlement(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
) -> Result<ManagedRootPublicationLease, ComponentLifecycleError> {
    let (lease, retained) = run_publication_blocking(move || {
        let retained = has_retained_settlement(&lease, component);
        (lease, retained)
    })
    .await
    .map_err(PrepareComponentIntentError::from)?;
    match retained.map_err(PrepareComponentIntentError::from)? {
        false => Ok(lease),
        true => Err(ComponentLifecycleError::UnacknowledgedSettlement),
    }
}

/// Settles any transaction a previous owner left in `component`'s lane.
pub(crate) async fn settle_prior_component_transaction(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
) -> Result<ManagedRootPublicationLease, ComponentLifecycleError> {
    let mut backoff = ComponentRetryBackoff::for_component(component);
    let driven = match recover_component_transaction(lease, component).await {
        ComponentStartupRecoveryResult::NoTransaction(lease) => return Ok(lease),
        ComponentStartupRecoveryResult::Settled(outcome) => ComponentDriven::Settled(outcome),
        ComponentStartupRecoveryResult::Transaction(execution) => {
            drive_component(ComponentProgress::Execution(execution), true, &mut backoff).await?
        }
    };
    Ok(driven_lease(driven))
}

pub(crate) fn driven_lease(driven: ComponentDriven) -> ManagedRootPublicationLease {
    match driven {
        ComponentDriven::NoTransaction(lease)
        | ComponentDriven::Settled(
            ComponentSettledOutcome::Committed(lease)
            | ComponentSettledOutcome::RolledBack { lease, .. },
        ) => lease,
    }
}

/// Drives a transaction to its settlement. `prior` recovers a previous owner's transaction,
/// which may prove that none remains.
async fn drive_component(
    mut progress: ComponentProgress,
    prior: bool,
    backoff: &mut ComponentRetryBackoff,
) -> Result<ComponentDriven, ComponentLifecycleError> {
    macro_rules! wait_or_suspend {
        ($progress:expr) => {
            if !backoff.wait().await {
                return Err(ComponentLifecycleError::Indeterminate(
                    ComponentPublicationRecovery {
                        progress: $progress,
                        prior,
                    },
                ));
            }
        };
    }
    loop {
        progress = match progress {
            ComponentProgress::Intent(candidate) => match candidate.publish_intent() {
                Ok(published) => {
                    ComponentProgress::Execution(execute_component_intent(published).await)
                }
                Err(ComponentIntentPublishFailure::BeforePromotion { candidate, cause }) => {
                    return before_effects(*candidate, cause, prior);
                }
                Err(failure @ ComponentIntentPublishFailure::PromotionAttempted { .. }) => {
                    ComponentProgress::IntentRecovery(failure)
                }
            },
            ComponentProgress::IntentRecovery(failure) => {
                match recover_component_intent_publication(failure).await {
                    Ok(ComponentIntentPublicationRecovery::Retry(candidate)) => {
                        wait_or_suspend!(ComponentProgress::Intent(candidate));
                        ComponentProgress::Intent(candidate)
                    }
                    Ok(ComponentIntentPublicationRecovery::Transaction(execution)) => {
                        ComponentProgress::Execution(execution)
                    }
                    Err(ComponentIntentPublishFailure::BeforePromotion { candidate, cause }) => {
                        return before_effects(*candidate, cause, prior);
                    }
                    Err(next @ ComponentIntentPublishFailure::PromotionAttempted { .. }) => {
                        wait_or_suspend!(ComponentProgress::IntentRecovery(next));
                        ComponentProgress::IntentRecovery(next)
                    }
                }
            }
            ComponentProgress::Execution(ComponentExecutionResult::Committed(receipt))
            | ComponentProgress::Execution(ComponentExecutionResult::RolledBack(receipt)) => {
                ComponentProgress::Settlement(settle_component_transaction(receipt).await)
            }
            ComponentProgress::Execution(ComponentExecutionResult::RecoveryRequired(recovery)) => {
                ComponentProgress::Recovery(recovery)
            }
            ComponentProgress::Recovery(recovery) => {
                wait_or_suspend!(ComponentProgress::Recovery(recovery));
                if prior {
                    match retry_prior_component_recovery(recovery).await {
                        ComponentPriorRecoveryRetryResult::NoTransaction(lease) => {
                            return Ok(ComponentDriven::NoTransaction(lease));
                        }
                        ComponentPriorRecoveryRetryResult::Settled(outcome) => {
                            return Ok(ComponentDriven::Settled(outcome));
                        }
                        ComponentPriorRecoveryRetryResult::RetryIntent(candidate) => {
                            ComponentProgress::Intent(candidate)
                        }
                        ComponentPriorRecoveryRetryResult::Transaction(execution) => {
                            ComponentProgress::Execution(execution)
                        }
                    }
                } else {
                    match retry_component_recovery(recovery).await {
                        ComponentRecoveryRetryResult::Settled(outcome) => {
                            return Ok(ComponentDriven::Settled(outcome));
                        }
                        ComponentRecoveryRetryResult::RetryIntent(candidate) => {
                            ComponentProgress::Intent(candidate)
                        }
                        ComponentRecoveryRetryResult::Transaction(execution) => {
                            ComponentProgress::Execution(execution)
                        }
                        ComponentRecoveryRetryResult::Retry(recovery) => {
                            ComponentProgress::Recovery(recovery)
                        }
                    }
                }
            }
            ComponentProgress::Settlement(ComponentSettlementResult::Settled(outcome)) => {
                return Ok(ComponentDriven::Settled(outcome));
            }
            ComponentProgress::Settlement(ComponentSettlementResult::Retry(retry)) => {
                wait_or_suspend!(ComponentProgress::Settlement(
                    ComponentSettlementResult::Retry(retry)
                ));
                ComponentProgress::Settlement(retry_component_settlement(retry).await)
            }
        };
    }
}

/// An intent that never reached its marker left no canonical effect, so a prior owner's
/// transaction ends there with its lease.
fn before_effects(
    candidate: ComponentIntentCandidate,
    cause: ComponentEffectsError,
    prior: bool,
) -> Result<ComponentDriven, ComponentLifecycleError> {
    if prior {
        return Ok(ComponentDriven::NoTransaction(candidate.into_lease()));
    }
    drop(candidate);
    Err(ComponentLifecycleError::BeforeEffects(cause))
}

pub(crate) enum ComponentClassification {
    NoEffect(ManagedRootPublicationLease),
    Mismatch(ManagedRootPublicationLease),
    Settled {
        lease: ManagedRootPublicationLease,
        evidence: ComponentSettlementEvidence,
    },
    Indeterminate(ComponentClassificationRecovery),
    /// Settling the prior transaction released its lease; classification starts over.
    Released,
}

#[must_use = "dropping recovery releases the exclusive publication authority"]
pub(crate) enum ComponentClassificationRecovery {
    Classify(ManagedRootPublicationLease),
    Prior(ComponentPublicationRecovery),
}

impl ComponentClassificationRecovery {
    pub(crate) async fn retry(
        self,
        component: ManagedComponentKind,
        is_candidate: impl Fn(&str) -> bool + Send + 'static,
    ) -> ComponentClassification {
        let driven = match self {
            Self::Classify(lease) => {
                return classify_settled_component(lease, component, is_candidate).await;
            }
            Self::Prior(recovery) => recovery.retry().await,
        };
        match driven {
            Ok(driven) => {
                classify_settled_component(driven_lease(driven), component, is_candidate).await
            }
            Err(ComponentLifecycleError::Indeterminate(recovery)) => {
                ComponentClassification::Indeterminate(Self::Prior(recovery))
            }
            Err(_) => ComponentClassification::Released,
        }
    }
}

/// Settles any prior transaction in `component`'s lane, then classifies its retained
/// settlement for the install record.
pub(crate) async fn classify_component_settlement(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
    is_candidate: impl Fn(&str) -> bool + Send + 'static,
) -> ComponentClassification {
    match settle_prior_component_transaction(lease, component).await {
        Ok(lease) => classify_settled_component(lease, component, is_candidate).await,
        Err(ComponentLifecycleError::Indeterminate(recovery)) => {
            ComponentClassification::Indeterminate(ComponentClassificationRecovery::Prior(recovery))
        }
        Err(_) => ComponentClassification::Released,
    }
}

async fn classify_settled_component(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
    is_candidate: impl Fn(&str) -> bool + Send + 'static,
) -> ComponentClassification {
    match classify_retained_settlement(lease, component, is_candidate).await {
        ComponentSettlementClassification::NoEffect(lease) => {
            ComponentClassification::NoEffect(lease)
        }
        ComponentSettlementClassification::Mismatch(lease) => {
            ComponentClassification::Mismatch(lease)
        }
        ComponentSettlementClassification::Settled { lease, evidence } => {
            ComponentClassification::Settled { lease, evidence }
        }
        ComponentSettlementClassification::Indeterminate(lease) => {
            ComponentClassification::Indeterminate(ComponentClassificationRecovery::Classify(lease))
        }
    }
}

async fn plan_component_publication<S>(
    lease: ManagedRootPublicationLease,
    projection: ManagedComponentProjection<'_>,
    component: ManagedComponentKind,
    sources: Vec<S>,
) -> Result<
    (
        ManagedRootPublicationLease,
        PlannedComponentProjection,
        BTreeMap<PortableRelativePath, S>,
        SparseSourceCounts,
    ),
    PrepareComponentIntentError,
>
where
    S: RetainedComponentPublicationSource + 'static,
{
    let projection_rows = projection_rows(component, &projection)?;
    let sources = index_sparse_sources(&projection_rows, sources)?;
    run_publication_blocking(move || {
        let planned = plan_projection(&lease, component, projection_rows)?;
        let source_counts = validate_sparse_source_coverage(&planned.table_rows, &sources)?;
        Ok::<_, PrepareComponentIntentError>((lease, planned, sources, source_counts))
    })
    .await?
}

/// Bounded by the process worker limit; overlaps per-file durability barriers.
const MAX_STAGING_WORKERS: usize = 4;

async fn prepare_component_intent_from_plan<S>(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
    activation_contract: Option<[u8; 32]>,
    planned_rows: Vec<ComponentTableRow>,
    planned_authority: Vec<ComponentPreparedCanonicalAuthority>,
    sources: BTreeMap<PortableRelativePath, S>,
    source_counts: SparseSourceCounts,
) -> Result<ComponentIntentCandidate, PrepareComponentIntentError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    let total_rows = planned_rows.len();
    let (mut lease, mut lane, mut builder, mut spool, mut sources) =
        run_publication_blocking(move || {
            let lane = ComponentLane::prepare_fresh(&lease, component)?;
            let transaction_nonce = *uuid::Uuid::new_v4().as_bytes();
            let builder = ComponentTableBuilder::new(component, total_rows, transaction_nonce)?;
            let builder = match activation_contract {
                Some(activation_contract) => builder.with_activation_contract(activation_contract),
                None => builder,
            };
            let spool = ComponentTableSpool::new(total_rows)?;
            Ok::<_, PrepareComponentIntentError>((lease, lane, builder, spool, sources))
        })
        .await??;
    if planned_rows.len() != planned_authority.len() {
        return Err(PrepareComponentIntentError::SourceSet);
    }
    let staging_workers = std::thread::available_parallelism()
        .map_or(2, |cores| cores.get().min(MAX_STAGING_WORKERS));
    let mut planned_rows = VecDeque::from(planned_rows);
    let mut planned_authority = VecDeque::from(planned_authority);
    let mut staged_sources = 0_usize;
    let mut dropped_exact_sources = 0_usize;
    let mut shard_index = 0_usize;
    let mut prepared_shards = Vec::new();
    prepared_shards
        .try_reserve_exact(total_rows.div_ceil(COMPONENT_TABLE_ROWS_PER_SHARD))
        .map_err(|_| PrepareComponentIntentError::SourceSet)?;
    while !planned_rows.is_empty() {
        let shard_len = planned_rows.len().min(COMPONENT_TABLE_ROWS_PER_SHARD);
        let mut shard_rows = Vec::new();
        let mut shard_authority = Vec::new();
        shard_rows
            .try_reserve_exact(shard_len)
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        shard_authority
            .try_reserve_exact(shard_len)
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        for _ in 0..shard_len {
            shard_rows.push(
                planned_rows
                    .pop_front()
                    .ok_or(PrepareComponentIntentError::SourceSet)?,
            );
            shard_authority.push(
                planned_authority
                    .pop_front()
                    .ok_or(PrepareComponentIntentError::SourceSet)?,
            );
        }
        let prepared = run_publication_blocking(move || {
            let buckets = lane.create_shard_buckets(shard_index)?;
            Ok::<_, PrepareComponentIntentError>((lease, lane, buckets, shard_rows))
        })
        .await??;
        let (returned_lease, returned_lane, buckets, shard_rows) = prepared;
        lease = returned_lease;
        lane = returned_lane;
        let mut table_rows = Vec::new();
        table_rows
            .try_reserve_exact(shard_len)
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        let mut prepared_rows = Vec::new();
        prepared_rows
            .try_reserve_exact(shard_len)
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        let mut batches = Vec::new();
        let mut batch = Vec::new();
        let mut bytes = 0;
        for (index, row) in shard_rows.iter().enumerate() {
            let source = sources.remove(&row.path);
            if row.prior_is_final() {
                dropped_exact_sources += usize::from(source.is_some());
                continue;
            }
            let source = source.ok_or(PrepareComponentIntentError::SourceSet)?;
            // Share worker admission for small files. A large file gets its own worker.
            if !batch.is_empty() && (batch.len() == 8 || bytes + row.final_size > 1 << 20) {
                batches.push(std::mem::take(&mut batch));
                bytes = 0;
            }
            bytes += row.final_size;
            batch.push((index, source, component_slot_name(index)?));
        }
        if !batch.is_empty() {
            batches.push(batch);
        }
        // Drain all started work before propagating a failure, then restore
        // the persisted row order by slot index.
        let bucket = buckets.staging();
        let staged: Vec<_> = futures_util::stream::iter(batches)
            .map(|batch| {
                bucket.import_batch(lease.lifetime_guard(), move |bucket| {
                    batch
                        .into_iter()
                        .map(|(index, source, slot)| {
                            Ok((index, source.stage_create_new(bucket, &slot)?))
                        })
                        .collect::<Result<Vec<_>, LoaderError>>()
                })
            })
            .buffer_unordered(staging_workers)
            .collect()
            .await;
        let mut staged_shard = Vec::new();
        staged_shard
            .try_reserve_exact(shard_len)
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        staged_shard.resize_with(shard_len, || None);
        for batch in staged {
            for (index, source) in batch? {
                staged_shard[index] = Some(source);
            }
        }
        let bucket = bucket.clone();
        let table = lane.table().clone();
        let (staged_shard, revisions) = run_publication_blocking(move || {
            bucket.sync_with(table.before_sync())?;
            let mut revisions = Vec::new();
            revisions
                .try_reserve_exact(staged_shard.len())
                .map_err(|_| PrepareComponentIntentError::SourceSet)?;
            // One window shares the bucket's validation across the shard.
            bucket.observe_validated(
                || {
                    for staged in &staged_shard {
                        revisions.push(
                            staged
                                .as_ref()
                                .map(StagedComponentPublicationSource::passive_revision)
                                .transpose()?,
                        );
                    }
                    Ok::<_, PrepareComponentIntentError>(())
                },
                PrepareComponentIntentError::from,
            )?;
            Ok::<_, PrepareComponentIntentError>((staged_shard, revisions))
        })
        .await??;
        let shard = shard_rows
            .into_iter()
            .zip(shard_authority)
            .zip(staged_shard.iter().zip(revisions));
        for ((row, authority), (staging, revision)) in shard {
            if let Some(staged) = staging {
                if !staged.matches(&row.path, row.kind, row.final_size, row.final_sha1) {
                    return Err(PrepareComponentIntentError::SourceSet);
                }
                staged_sources += 1;
            }
            prepared_rows.push(authority.with_staging(revision));
            table_rows.push(row);
        }
        prepared_shards.push(buckets.prepared_authority(prepared_rows)?);
        let pushed = run_publication_blocking(move || {
            let (encoded, descriptor) = builder.push_shard(table_rows)?;
            spool.append(encoded, descriptor)?;
            Ok::<_, PrepareComponentIntentError>((lease, lane, builder, spool))
        })
        .await??;
        (lease, lane, builder, spool) = pushed;
        shard_index += 1;
    }
    if !planned_authority.is_empty()
        || !sources.is_empty()
        || staged_sources != source_counts.required
        || dropped_exact_sources != source_counts.supplied_exact
    {
        return Err(PrepareComponentIntentError::SourceSet);
    }
    let candidate = run_publication_blocking(move || {
        let (manifest, summary) = builder.finish()?;
        let replay = spool.finish(&manifest)?;
        let (durable_summary, table_files) = lane.publish_table(replay, &manifest)?;
        validate_table_summary(&summary, &durable_summary, manifest.shards.len(), &manifest)?;
        Ok::<_, PrepareComponentIntentError>(lane.into_prepared_intent_candidate(
            lease,
            manifest,
            durable_summary,
            table_files,
            prepared_shards,
        )?)
    })
    .await??;
    Ok(candidate)
}

#[cfg(test)]
async fn prepare_component_intent<S>(
    lease: ManagedRootPublicationLease,
    authority: &PendingKnownGoodInstallAuthority,
    component: ManagedComponentKind,
    sources: Vec<S>,
) -> Result<ComponentIntentCandidate, PrepareComponentIntentError>
where
    S: RetainedComponentPublicationSource + 'static,
{
    let projection = authority
        .component_projection(component_projection_contract(component))
        .map_err(|_| PrepareComponentIntentError::Projection)?;
    let (lease, planned, sources, source_counts) =
        plan_component_publication(lease, projection, component, sources).await?;
    prepare_component_intent_from_plan(
        lease,
        component,
        None,
        planned.table_rows,
        planned.authority,
        sources,
        source_counts,
    )
    .await
}

fn projection_rows(
    component: ManagedComponentKind,
    projection: &crate::known_good::ManagedComponentProjection<'_>,
) -> Result<Vec<ComponentProjectionRow>, PrepareComponentIntentError> {
    if projection.component() != component_projection_contract(component) {
        return Err(PrepareComponentIntentError::Projection);
    }
    let mut rows = Vec::new();
    let mut portable_paths = BTreeSet::new();
    rows.try_reserve_exact(projection.entry_count())
        .map_err(|_| PrepareComponentIntentError::SourceSet)?;
    for projected in projection.entries().iter().copied() {
        let entry = projected.entry();
        let relative_path = component_row_path(component, entry)?;
        if !portable_paths.insert(relative_path.key()) {
            return Err(PrepareComponentIntentError::Projection);
        }
        let kind = component_artifact_kind(component, entry.kind())?;
        let (sha1, size) = sha1_integrity(component, entry.integrity())?;
        rows.push(ComponentProjectionRow {
            inventory_ordinal: u32::try_from(projected.inventory_ordinal())
                .map_err(|_| PrepareComponentIntentError::Projection)?,
            path: relative_path,
            kind,
            size,
            sha1,
        });
    }
    if component == ManagedComponentKind::VersionBundle {
        // Version bundle entries come from two physical roots.
        rows.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    }
    Ok(rows)
}

fn index_sparse_sources<S>(
    projection: &[ComponentProjectionRow],
    sources: Vec<S>,
) -> Result<BTreeMap<PortableRelativePath, S>, PrepareComponentIntentError>
where
    S: RetainedComponentPublicationSource,
{
    let mut indexed = BTreeMap::new();
    for source in sources {
        let relative_path = source.relative_path();
        let index = projection
            .binary_search_by(|row| row.path.cmp(relative_path))
            .map_err(|_| PrepareComponentIntentError::SourceSet)?;
        let expected = &projection[index];
        if source.kind() != expected.kind
            || source.observed_size() != expected.size
            || source.observed_sha1() != expected.sha1
        {
            return Err(PrepareComponentIntentError::SourceSet);
        }
        if indexed.insert(relative_path.clone(), source).is_some() {
            return Err(PrepareComponentIntentError::SourceSet);
        }
    }
    Ok(indexed)
}

fn plan_projection(
    lease: &ManagedRootPublicationLease,
    component: ManagedComponentKind,
    projection: Vec<ComponentProjectionRow>,
) -> Result<PlannedComponentProjection, PrepareComponentIntentError> {
    lease.root().observe_validated(
        || {
            let mut rows = Vec::new();
            let mut authority = Vec::new();
            rows.try_reserve_exact(projection.len())
                .map_err(|_| PrepareComponentIntentError::SourceSet)?;
            authority
                .try_reserve_exact(projection.len())
                .map_err(|_| PrepareComponentIntentError::SourceSet)?;
            let mut all_exact = true;
            let mut parents = ComponentCanonicalParents::read_only(lease.root(), component);
            for projected in projection {
                let prepared = parents.observe_prepared(&projected.path)?;
                let row = ComponentTableRow {
                    inventory_ordinal: projected.inventory_ordinal,
                    final_size: projected.size,
                    final_sha1: projected.sha1,
                    kind: projected.kind,
                    path: projected.path,
                    first_created_depth: prepared.first_created_depth,
                    prior: prepared.prior,
                };
                all_exact &= row.prior_is_final();
                rows.push(row);
                authority.push(prepared.authority);
            }
            parents.finish()?;
            lease.revalidate()?;
            Ok(PlannedComponentProjection {
                table_rows: rows,
                authority,
                all_exact,
            })
        },
        PrepareComponentIntentError::from,
    )
}

async fn revalidate_exact_component_projection(
    lease: ManagedRootPublicationLease,
    component: ManagedComponentKind,
    rows: Vec<ComponentTableRow>,
) -> Result<ManagedRootPublicationLease, PrepareComponentIntentError> {
    let lease = run_publication_blocking(move || {
        lease.revalidate()?;
        lease.root().observe_validated(
            || {
                let mut parents = ComponentCanonicalParents::read_only(lease.root(), component);
                for row in rows {
                    let planned = parents.plan(&row.path)?;
                    let ComponentCanonicalObservation::Regular(observed) = planned.observe()?
                    else {
                        return Err(PrepareComponentIntentError::CanonicalChanged);
                    };
                    if observed.size() != row.final_size || observed.sha1() != row.final_sha1 {
                        return Err(PrepareComponentIntentError::CanonicalChanged);
                    }
                }
                parents.finish()?;
                Ok(())
            },
            PrepareComponentIntentError::from,
        )?;
        lease.revalidate()?;
        Ok::<_, PrepareComponentIntentError>(lease)
    })
    .await??;
    lease.revalidate()?;
    Ok(lease)
}

fn validate_sparse_source_coverage<S>(
    planned: &[ComponentTableRow],
    sources: &BTreeMap<PortableRelativePath, S>,
) -> Result<SparseSourceCounts, PrepareComponentIntentError>
where
    S: RetainedComponentPublicationSource,
{
    let mut counts = SparseSourceCounts {
        required: 0,
        supplied_exact: 0,
    };
    for row in planned {
        if row.prior_is_final() {
            if sources.contains_key(&row.path) {
                counts.supplied_exact += 1;
            }
        } else {
            let source = sources
                .get(&row.path)
                .ok_or(PrepareComponentIntentError::SourceSet)?;
            if row.prior.is_some() && source.requires_exact_prior() {
                return Err(PrepareComponentIntentError::CanonicalChanged);
            }
            counts.required += 1;
        }
    }
    if sources.len() != counts.required + counts.supplied_exact {
        return Err(PrepareComponentIntentError::SourceSet);
    }
    Ok(counts)
}

fn component_projection_contract(component: ManagedComponentKind) -> ManagedKnownGoodComponent {
    match component {
        ManagedComponentKind::Libraries => ManagedKnownGoodComponent::Libraries,
        ManagedComponentKind::Assets => ManagedKnownGoodComponent::Assets,
        ManagedComponentKind::VersionBundle => ManagedKnownGoodComponent::VersionBundle,
    }
}

/// A projected entry's path relative to the component's canonical root. Version bundle
/// rows are relative to the managed root: log configs under `assets/`, the rest under
/// `versions/`.
fn component_row_path(
    component: ManagedComponentKind,
    entry: &crate::known_good::KnownGoodEntry,
) -> Result<PortableRelativePath, PrepareComponentIntentError> {
    let physical_root = match (component, entry.root(), entry.kind()) {
        (ManagedComponentKind::Libraries, KnownGoodRoot::Libraries, _)
        | (ManagedComponentKind::Assets, KnownGoodRoot::Assets, _) => None,
        (
            ManagedComponentKind::VersionBundle,
            KnownGoodRoot::Versions,
            KnownGoodArtifactKind::VersionMetadata | KnownGoodArtifactKind::ClientJar,
        ) => Some("versions"),
        (
            ManagedComponentKind::VersionBundle,
            KnownGoodRoot::Assets,
            KnownGoodArtifactKind::LogConfig,
        ) => Some("assets"),
        _ => return Err(PrepareComponentIntentError::Projection),
    };
    let path = match physical_root {
        Some(physical_root) => {
            PortableRelativePath::new(&format!("{physical_root}/{}", entry.path().as_str()))
        }
        None => PortableRelativePath::new(entry.path().as_str()),
    };
    path.map_err(|_| PrepareComponentIntentError::Projection)
}

fn component_artifact_kind(
    component: ManagedComponentKind,
    kind: KnownGoodArtifactKind,
) -> Result<ManagedComponentArtifactKind, PrepareComponentIntentError> {
    match (component, kind) {
        (ManagedComponentKind::Libraries, KnownGoodArtifactKind::Library) => {
            Ok(ManagedComponentArtifactKind::Library)
        }
        (ManagedComponentKind::Libraries, KnownGoodArtifactKind::NativeLibrary) => {
            Ok(ManagedComponentArtifactKind::NativeLibrary)
        }
        (ManagedComponentKind::Assets, KnownGoodArtifactKind::AssetIndex) => {
            Ok(ManagedComponentArtifactKind::AssetIndex)
        }
        (ManagedComponentKind::Assets, KnownGoodArtifactKind::AssetObject) => {
            Ok(ManagedComponentArtifactKind::AssetObject)
        }
        (ManagedComponentKind::VersionBundle, KnownGoodArtifactKind::VersionMetadata) => {
            Ok(ManagedComponentArtifactKind::VersionMetadata)
        }
        (ManagedComponentKind::VersionBundle, KnownGoodArtifactKind::ClientJar) => {
            Ok(ManagedComponentArtifactKind::ClientJar)
        }
        (ManagedComponentKind::VersionBundle, KnownGoodArtifactKind::LogConfig) => {
            Ok(ManagedComponentArtifactKind::LogConfig)
        }
        (
            ManagedComponentKind::Libraries
            | ManagedComponentKind::Assets
            | ManagedComponentKind::VersionBundle,
            _,
        ) => Err(PrepareComponentIntentError::Projection),
    }
}

fn sha1_integrity(
    component: ManagedComponentKind,
    integrity: &KnownGoodIntegrity,
) -> Result<([u8; 20], u64), PrepareComponentIntentError> {
    match integrity {
        KnownGoodIntegrity::Sha1 { digest, size } => Ok((digest.to_bytes(), *size)),
        KnownGoodIntegrity::ExactBytes { digest, size }
            if component == ManagedComponentKind::VersionBundle =>
        {
            Ok((digest.to_bytes(), *size))
        }
        KnownGoodIntegrity::ExactBytes { .. }
        | KnownGoodIntegrity::Directory
        | KnownGoodIntegrity::LinkTarget(_) => Err(PrepareComponentIntentError::Projection),
    }
}

fn validate_table_summary(
    built: &ComponentTableSummary,
    durable: &ComponentTableSummary,
    durable_shards: usize,
    manifest: &ComponentIntentManifest,
) -> Result<(), PrepareComponentIntentError> {
    if built != durable || durable_shards != manifest.shards.len() {
        return Err(PrepareComponentIntentError::TableSummary);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::component::publication::COMPONENT_INTENT_FILE;
    use crate::managed::component::table::decode_component_table_shard;
    use sha1::{Digest as _, Sha1};
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct TestSourceEvents {
        staged: AtomicUsize,
        dropped: AtomicUsize,
    }

    #[derive(Clone)]
    struct TestSource {
        identity: ComponentPublicationSourceIdentity,
        bytes: Vec<u8>,
        events: Option<Arc<TestSourceEvents>>,
    }

    impl Drop for TestSource {
        fn drop(&mut self) {
            if let Some(events) = &self.events {
                events.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl RetainedComponentPublicationSource for TestSource {
        fn relative_path(&self) -> &PortableRelativePath {
            &self.identity.relative_path
        }

        fn kind(&self) -> ManagedComponentArtifactKind {
            self.identity.kind
        }

        fn observed_size(&self) -> u64 {
            self.identity.size
        }

        fn observed_sha1(&self) -> [u8; 20] {
            self.identity.sha1
        }

        fn into_reader(self) -> Result<impl Read + Seek, LoaderError> {
            if let Some(events) = &self.events {
                events.staged.fetch_add(1, Ordering::SeqCst);
            }
            Ok(std::io::Cursor::new(self.bytes.clone()))
        }
    }

    fn test_source(
        path: &str,
        kind: ManagedComponentArtifactKind,
        bytes: impl Into<Vec<u8>>,
    ) -> TestSource {
        let bytes = bytes.into();
        TestSource {
            identity: ComponentPublicationSourceIdentity::new(
                PortableRelativePath::new(path).expect("test source path"),
                kind,
                u64::try_from(bytes.len()).expect("test source size"),
                Sha1::digest(&bytes).into(),
            ),
            bytes,
            events: None,
        }
    }

    fn tracked_test_source(
        path: &str,
        kind: ManagedComponentArtifactKind,
        bytes: impl Into<Vec<u8>>,
    ) -> (TestSource, Arc<TestSourceEvents>) {
        let mut source = test_source(path, kind, bytes);
        let events = Arc::new(TestSourceEvents::default());
        source.events = Some(Arc::clone(&events));
        (source, events)
    }

    fn test_authority(
        component: ManagedComponentKind,
        sources: &[TestSource],
    ) -> PendingKnownGoodInstallAuthority {
        let root = match component {
            ManagedComponentKind::Libraries => KnownGoodRoot::Libraries,
            ManagedComponentKind::Assets => KnownGoodRoot::Assets,
            ManagedComponentKind::VersionBundle => {
                unreachable!("component tests cover libraries and assets")
            }
        };
        PendingKnownGoodInstallAuthority::component_for_test(sources.iter().map(|source| {
            (
                root.clone(),
                source.identity.relative_path.as_str().to_string(),
                match source.identity.kind {
                    ManagedComponentArtifactKind::Library => KnownGoodArtifactKind::Library,
                    ManagedComponentArtifactKind::NativeLibrary => {
                        KnownGoodArtifactKind::NativeLibrary
                    }
                    ManagedComponentArtifactKind::AssetIndex => KnownGoodArtifactKind::AssetIndex,
                    ManagedComponentArtifactKind::AssetObject => KnownGoodArtifactKind::AssetObject,
                    ManagedComponentArtifactKind::VersionMetadata => {
                        KnownGoodArtifactKind::VersionMetadata
                    }
                    ManagedComponentArtifactKind::ClientJar => KnownGoodArtifactKind::ClientJar,
                    ManagedComponentArtifactKind::LogConfig => KnownGoodArtifactKind::LogConfig,
                },
                source.identity.sha1,
                source.identity.size,
            )
        }))
    }

    async fn test_lease(temporary: &tempfile::TempDir) -> ManagedRootPublicationLease {
        let root = ManagedDir::open_root(temporary.path()).expect("test managed root");
        ManagedRootPublicationLease::acquire(root)
            .await
            .expect("test publication lease")
    }

    async fn prepared_mixed_candidate(
        temporary: &tempfile::TempDir,
    ) -> (ComponentIntentCandidate, PortableRelativePath, Vec<u8>) {
        let inherited_bytes = b"inherited-authority".to_vec();
        let inherited = test_source(
            "org/example/inherited.jar",
            ManagedComponentArtifactKind::Library,
            inherited_bytes.clone(),
        );
        let fresh = test_source(
            "org/example/fresh.jar",
            ManagedComponentArtifactKind::NativeLibrary,
            b"fresh-authority".to_vec(),
        );
        let inherited_path = inherited.identity.relative_path.clone();
        let canonical = inherited_path.join_under(&temporary.path().join("libraries"));
        fs::create_dir_all(canonical.parent().expect("canonical parent")).unwrap();
        fs::write(&canonical, &inherited_bytes).unwrap();
        let authority =
            test_authority(ManagedComponentKind::Libraries, &[inherited, fresh.clone()]);
        let candidate = prepare_component_intent(
            test_lease(temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            vec![fresh],
        )
        .await
        .expect("prepared mixed candidate");
        (candidate, inherited_path, inherited_bytes)
    }

    fn observed_identity(
        temporary: &tempfile::TempDir,
        path: &PortableRelativePath,
    ) -> ManagedFileIdentity {
        let root = ManagedDir::open_root(temporary.path()).expect("managed test root");
        let plan = plan_component_canonical_path(&root, ManagedComponentKind::Libraries, path)
            .expect("canonical plan");
        let ComponentCanonicalObservation::Regular(observed) =
            plan.observe().expect("canonical observation")
        else {
            panic!("canonical test file must exist")
        };
        observed.guard().identity()
    }

    fn component_root_name(component: ManagedComponentKind) -> &'static str {
        match component {
            ManagedComponentKind::Libraries => "libraries",
            ManagedComponentKind::Assets => "assets",
            ManagedComponentKind::VersionBundle => {
                unreachable!("component tests cover libraries and assets")
            }
        }
    }

    fn component_test_kinds(
        component: ManagedComponentKind,
    ) -> (ManagedComponentArtifactKind, ManagedComponentArtifactKind) {
        match component {
            ManagedComponentKind::Libraries => (
                ManagedComponentArtifactKind::Library,
                ManagedComponentArtifactKind::NativeLibrary,
            ),
            ManagedComponentKind::Assets => (
                ManagedComponentArtifactKind::AssetIndex,
                ManagedComponentArtifactKind::AssetObject,
            ),
            ManagedComponentKind::VersionBundle => {
                unreachable!("component tests cover libraries and assets")
            }
        }
    }

    fn assert_component_lane_settled(
        temporary: &tempfile::TempDir,
        component: ManagedComponentKind,
    ) {
        let lane = temporary
            .path()
            .join(".axial-publication")
            .join(component_root_name(component));
        for directory in [
            "table",
            "staging",
            "quarantine",
            "ancestors/records",
            "ancestors/staging",
        ] {
            assert!(
                fs::read_dir(lane.join(directory)).unwrap().next().is_none(),
                "settled component directory {directory} retained residue"
            );
        }
        for marker in ["intent.bin", "outcome.bin", "settlement.bin"] {
            assert!(!lane.join(marker).exists());
        }
    }

    fn assert_component_lane_absent(
        temporary: &tempfile::TempDir,
        component: ManagedComponentKind,
    ) {
        assert!(
            !temporary
                .path()
                .join(".axial-publication")
                .join(component_root_name(component))
                .exists(),
            "exact component projection created a publication lane"
        );
    }

    fn assert_no_component_lanes(temporary: &tempfile::TempDir) {
        for name in ["libraries", "assets"] {
            assert!(
                !temporary
                    .path()
                    .join(".axial-publication")
                    .join(name)
                    .exists(),
                "component lane {name} was created before admission"
            );
            assert!(
                !temporary.path().join(name).exists(),
                "canonical component root {name} was created before admission"
            );
        }
        let publication_entries = fs::read_dir(temporary.path().join(".axial-publication"))
            .expect("publication root")
            .map(|entry| entry.expect("publication entry").file_name())
            .collect::<Vec<_>>();
        assert_eq!(
            publication_entries,
            [std::ffi::OsString::from("publication.lock")]
        );
    }

    #[tokio::test]
    async fn asset_tree_resumes_verified_files_and_rejects_late_changes() {
        use ManagedComponentArtifactKind::{AssetIndex, AssetObject};
        let sources = [
            test_source("indexes/sample.json", AssetIndex, b"{}"),
            test_source("objects/ab/abcd", AssetObject, b"data"),
        ];
        let authority = test_authority(ManagedComponentKind::Assets, &sources);
        let expected = ManagedTreeSnapshot::assets(sources.iter().map(|file| {
            let id = &file.identity;
            (id.relative_path.clone(), id.size, id.sha1)
        }))
        .unwrap();
        let write = |tree: &AssetStage, file: &TestSource| {
            let id = &file.identity;
            tree.write(&id.relative_path, file.bytes.clone().into(), id.sha1)
                .unwrap()
        };
        for change in ["none", "corrupt", "extra", "destination"] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
            let lease = test_lease(&temporary).await;
            let open = || AssetStage::open(lease.root(), &expected).unwrap();
            let stage = open().unwrap();
            assert!(open().is_none());
            write(&stage, &sources[0]);
            drop(stage);
            let stage = open().unwrap();
            assert!(stage.contains(sources[0].relative_path()));
            assert!(!stage.contains(sources[1].relative_path()));
            write(&stage, &sources[1]);
            let canonical = temporary.path().join("assets");
            assert!(!canonical.exists());
            match change {
                "corrupt" => fs::write(stage.tree.path().join("objects/ab/abcd"), b"evil").unwrap(),
                "extra" => fs::write(stage.tree.path().join("extra"), b"").unwrap(),
                "destination" => fs::create_dir(&canonical).unwrap(),
                _ => {}
            }
            let projection = authority
                .component_projection(ManagedKnownGoodComponent::Assets)
                .unwrap();
            let result = Arc::new(stage).publish(lease, projection).await;
            if change == "none" {
                assert!(matches!(
                    result,
                    Ok(ManagedComponentLifecycleOutcome::Committed(_))
                ));
                assert_eq!(
                    fs::read(canonical.join("objects/ab/abcd")).unwrap(),
                    b"data"
                );
            } else {
                assert!(result.is_err());
                assert_eq!(canonical.exists(), change == "destination");
                assert!(!canonical.join("objects").exists());
            }
        }
    }

    #[tokio::test]
    async fn writers_that_start_together_share_a_new_bucket() {
        const WRITERS: usize = 8;
        let buckets: Vec<Vec<_>> = (0..=u8::MAX)
            .map(|bucket| {
                (0..WRITERS)
                    .map(|writer| {
                        let path = format!("objects/{bucket:02x}/{bucket:02x}{writer:038x}");
                        PortableRelativePath::new(&path).unwrap()
                    })
                    .collect()
            })
            .collect();
        let sha1: [u8; 20] = Sha1::digest(b"data").into();
        let expected = ManagedTreeSnapshot::assets(
            buckets.iter().flatten().map(|path| (path.clone(), 4, sha1)),
        )
        .unwrap();
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
        let lease = test_lease(&temporary).await;
        let stage = AssetStage::open(lease.root(), &expected).unwrap().unwrap();
        let start = std::sync::Barrier::new(WRITERS);
        let failures = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let (stage, start, failures, buckets) = (&stage, &start, &failures, &buckets);
                scope.spawn(move || {
                    for bucket in buckets {
                        start.wait();
                        let bytes = bytes::Bytes::from_static(b"data");
                        if let Err(error) = stage.write(&bucket[writer], bytes, sha1) {
                            failures.lock().unwrap().push(error.to_string());
                        }
                    }
                });
            }
        });
        assert_eq!(failures.into_inner().unwrap(), Vec::<String>::new());
        assert!(stage.tree.asset_snapshot(&expected).unwrap() == expected);
    }

    #[tokio::test]
    async fn exact_projection_drops_supplied_source_without_creating_a_lane() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let (kind, _) = component_test_kinds(component);
            let path = match component {
                ManagedComponentKind::Libraries => "org/example/exact.jar",
                ManagedComponentKind::Assets => "indexes/exact.json",
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let bytes = format!("exact-{}", component_root_name(component)).into_bytes();
            let (source, events) = tracked_test_source(path, kind, bytes.clone());
            let authority = test_authority(component, std::slice::from_ref(&source));
            let canonical = source
                .identity
                .relative_path
                .join_under(&temporary.path().join(component_root_name(component)));
            fs::create_dir_all(canonical.parent().expect("canonical parent")).unwrap();
            fs::write(&canonical, &bytes).unwrap();

            let outcome = publish_managed_component(
                test_lease(&temporary).await,
                &authority,
                component,
                vec![source],
            )
            .await
            .expect("exact component no-effect publication");

            assert!(matches!(
                outcome,
                ManagedComponentLifecycleOutcome::Committed(_)
            ));
            assert_eq!(events.staged.load(Ordering::SeqCst), 0);
            assert_eq!(events.dropped.load(Ordering::SeqCst), 1);
            assert_eq!(fs::read(canonical).unwrap(), bytes);
            assert_component_lane_absent(&temporary, component);
        }
    }

    #[tokio::test]
    async fn large_exact_projection_streams_without_a_publication_lane() {
        const ROWS: usize = 384;

        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let sources = (0..ROWS)
            .map(|index| {
                test_source(
                    &format!("org/example/{index:03}.jar"),
                    ManagedComponentArtifactKind::Library,
                    format!("exact-{index:03}").into_bytes(),
                )
            })
            .collect::<Vec<_>>();
        for source in &sources {
            let canonical = source
                .identity
                .relative_path
                .join_under(&temporary.path().join("libraries"));
            fs::create_dir_all(canonical.parent().expect("canonical parent")).unwrap();
            fs::write(canonical, &source.bytes).unwrap();
        }
        let authority = test_authority(ManagedComponentKind::Libraries, &sources);

        let outcome = publish_managed_component::<TestSource>(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            Vec::new(),
        )
        .await
        .expect("large exact projection must stream file guards");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::Committed(_)
        ));
        assert_component_lane_absent(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn empty_projection_commits_without_creating_a_lane() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let other_component = match component {
                ManagedComponentKind::Libraries => ManagedComponentKind::Assets,
                ManagedComponentKind::Assets => ManagedComponentKind::Libraries,
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let (other_kind, _) = component_test_kinds(other_component);
            let other_source = test_source(
                match other_component {
                    ManagedComponentKind::Libraries => "org/example/other.jar",
                    ManagedComponentKind::Assets => "indexes/other.json",
                    ManagedComponentKind::VersionBundle => {
                        unreachable!("component tests cover libraries and assets")
                    }
                },
                other_kind,
                b"other-component".to_vec(),
            );
            let authority = test_authority(other_component, &[other_source]);

            let outcome = publish_managed_component::<TestSource>(
                test_lease(&temporary).await,
                &authority,
                component,
                Vec::new(),
            )
            .await
            .expect("empty projection no-effect publication");

            assert!(matches!(
                outcome,
                ManagedComponentLifecycleOutcome::Committed(_)
            ));
            assert_component_lane_absent(&temporary, component);
        }
    }

    #[tokio::test]
    async fn exact_projection_rejects_same_size_mutation_between_hash_passes() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "org/example/exact.jar",
            ManagedComponentArtifactKind::Library,
            b"expected".to_vec(),
        );
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            std::slice::from_ref(&source),
        );
        let canonical = source
            .identity
            .relative_path
            .join_under(&temporary.path().join("libraries"));
        fs::create_dir_all(canonical.parent().expect("canonical parent")).unwrap();
        fs::write(&canonical, b"expected").unwrap();
        let mutation_path = canonical.clone();
        fault::arm(
            temporary.path(),
            Fault::ExactBeforeFinalValidation,
            Some(Box::new(move || {
                fs::write(mutation_path, b"mutated!").expect("same-size mutation");
            })),
        );

        let error = match publish_managed_component::<TestSource>(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            Vec::new(),
        )
        .await
        {
            Err(error) => error,
            Ok(_) => panic!("second guarded hash must reject same-size mutation"),
        };

        assert!(matches!(
            error,
            ComponentLifecycleError::Prepare(PrepareComponentIntentError::CanonicalChanged)
        ));
        assert_eq!(fs::read(canonical).unwrap(), b"mutated!");
        assert_component_lane_absent(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn an_exit_while_files_are_copied_does_not_block_the_next_install() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "org/example/library.jar",
            ManagedComponentArtifactKind::Library,
            b"library".to_vec(),
        );
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            std::slice::from_ref(&source),
        );
        let interrupted = prepare_component_intent(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            vec![source.clone()],
        )
        .await
        .expect("copy the files");
        drop(interrupted);
        let lane = temporary.path().join(".axial-publication/libraries");
        let copied = lane.join("staging/000000/000");
        assert!(copied.is_file());
        fs::write(copied, b"lib").unwrap();
        let unfinished = format!(".axial-stage-{}", "0".repeat(32));
        for directory in ["staging/000000", "table", "."] {
            fs::write(lane.join(directory).join(&unfinished), b"lib").unwrap();
        }

        let outcome = tokio::time::timeout(
            Duration::from_secs(10),
            publish_managed_component(
                test_lease(&temporary).await,
                &authority,
                ManagedComponentKind::Libraries,
                vec![source],
            ),
        )
        .await
        .expect("the install does not wait for the leftovers")
        .expect("install after the restart");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::Committed(_)
        ));
        assert_eq!(
            fs::read(temporary.path().join("libraries/org/example/library.jar")).unwrap(),
            b"library"
        );
        assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn exact_projection_settles_prior_transaction_before_no_effect_return() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "org/example/exact.jar",
            ManagedComponentArtifactKind::Library,
            b"expected".to_vec(),
        );
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            std::slice::from_ref(&source),
        );
        let prior_candidate = prepare_component_intent(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            vec![source.clone()],
        )
        .await
        .expect("prepare prior transaction");
        let prior_published = prior_candidate
            .publish_intent()
            .unwrap_or_else(|_| panic!("publish prior transaction"));
        let ComponentExecutionResult::Committed(prior_receipt) =
            execute_component_intent(prior_published).await
        else {
            panic!("prior transaction must commit")
        };
        let (lease, component) = prior_receipt.into_restart_seed();
        assert_eq!(component, ManagedComponentKind::Libraries);
        let lane = temporary.path().join(".axial-publication/libraries");
        assert!(lane.join("outcome.bin").exists());
        let reached_no_effect = Arc::new(AtomicUsize::new(0));
        let hook_counter = Arc::clone(&reached_no_effect);
        let hook_lane = lane.clone();
        fault::arm(
            temporary.path(),
            Fault::ExactBeforeFinalValidation,
            Some(Box::new(move || {
                assert!(!hook_lane.join("outcome.bin").exists());
                assert!(!hook_lane.join("settlement.bin").exists());
                hook_counter.fetch_add(1, Ordering::SeqCst);
            })),
        );

        let outcome = publish_managed_component::<TestSource>(
            lease,
            &authority,
            ManagedComponentKind::Libraries,
            Vec::new(),
        )
        .await
        .expect("settle prior transaction before exact no-effect return");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::Committed(_)
        ));
        assert_eq!(reached_no_effect.load(Ordering::SeqCst), 1);
        assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn lifecycle_recovers_attempted_intent_and_retries_committed_settlement() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let (kind, _) = component_test_kinds(component);
            let path = match component {
                ManagedComponentKind::Libraries => "org/example/current.jar",
                ManagedComponentKind::Assets => "indexes/current.json",
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let bytes = format!("current-{}", component_root_name(component)).into_bytes();
            let source = test_source(path, kind, bytes.clone());
            let authority = test_authority(component, std::slice::from_ref(&source));
            fault::arm(temporary.path(), Fault::IntentWithoutMarker, None);
            fault::arm(temporary.path(), Fault::AfterSettlementPromotion, None);

            let outcome = publish_managed_component(
                test_lease(&temporary).await,
                &authority,
                component,
                vec![source],
            )
            .await
            .expect("recover and settle current component transaction");
            let ManagedComponentLifecycleOutcome::Committed(receipt) = outcome else {
                panic!("recovered transaction must commit");
            };
            let lease = receipt.into_lease();

            lease.revalidate().expect("returned publication lease");
            assert_eq!(
                fs::read(
                    temporary
                        .path()
                        .join(component_root_name(component))
                        .join(path),
                )
                .unwrap(),
                bytes
            );
            assert!(!fault::pending(temporary.path()));
            assert_component_lane_settled(&temporary, component);
            let other = match component {
                ManagedComponentKind::Libraries => "assets",
                ManagedComponentKind::Assets => "libraries",
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            assert!(!temporary.path().join(other).exists());
        }
    }

    #[tokio::test]
    async fn lifecycle_settles_current_rollback_as_typed_outcome() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "org/example/rollback.jar",
            ManagedComponentArtifactKind::Library,
            b"rollback-library".to_vec(),
        );
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            std::slice::from_ref(&source),
        );
        fault::arm(temporary.path(), Fault::RowFailure, None);

        let outcome = publish_managed_component(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            vec![source],
        )
        .await
        .expect("current rollback must settle");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::RolledBack
        ));
        assert!(!temporary.path().join("libraries").exists());
        assert!(!fault::pending(temporary.path()));
        assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn lifecycle_retries_crash_recovery_and_rolled_back_settlement() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let sources = vec![
            test_source(
                "org/example/0.jar",
                ManagedComponentArtifactKind::Library,
                b"first-library".to_vec(),
            ),
            test_source(
                "org/example/1.jar",
                ManagedComponentArtifactKind::Library,
                b"second-library".to_vec(),
            ),
        ];
        let authority = test_authority(ManagedComponentKind::Libraries, &sources);
        fault::arm(temporary.path(), Fault::RowUnsettled, None);
        fault::arm(temporary.path(), Fault::AfterSettlementPromotion, None);

        let outcome = publish_managed_component(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            sources,
        )
        .await
        .expect("reconciled current rollback must settle");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::RolledBack
        ));
        assert!(!temporary.path().join("libraries").exists());
        assert!(!fault::pending(temporary.path()));
        assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn lifecycle_classifies_before_promotion_as_preeffect() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "org/example/preeffect.jar",
            ManagedComponentArtifactKind::Library,
            b"preeffect-library".to_vec(),
        );
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            std::slice::from_ref(&source),
        );
        fault::arm(temporary.path(), Fault::IntentBeforePromotion, None);

        let error = match publish_managed_component(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            vec![source],
        )
        .await
        {
            Err(error) => error,
            Ok(_) => panic!("before-promotion failure must not enter recovery"),
        };

        assert!(matches!(error, ComponentLifecycleError::BeforeEffects(_)));
        assert!(!temporary.path().join("libraries").exists());
        assert!(
            !temporary
                .path()
                .join(".axial-publication/libraries/intent.bin")
                .exists()
        );
    }

    #[tokio::test]
    async fn lifecycle_settles_different_prior_commit_before_current_replacement() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let (kind, _) = component_test_kinds(component);
            let path = match component {
                ManagedComponentKind::Libraries => "org/example/replaced.jar",
                ManagedComponentKind::Assets => "indexes/replaced.json",
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let prior = test_source(path, kind, b"prior-component".to_vec());
            let prior_authority = test_authority(component, std::slice::from_ref(&prior));
            let prior_candidate = prepare_component_intent(
                test_lease(&temporary).await,
                &prior_authority,
                component,
                vec![prior],
            )
            .await
            .expect("prepare prior transaction");
            let prior_published = prior_candidate
                .publish_intent()
                .unwrap_or_else(|_| panic!("publish prior transaction"));
            let ComponentExecutionResult::Committed(prior_receipt) =
                execute_component_intent(prior_published).await
            else {
                panic!("prior transaction must reach committed outcome")
            };
            let (lease, observed_component) = prior_receipt.into_restart_seed();
            assert_eq!(observed_component, component);

            let current = test_source(path, kind, b"current-component".to_vec());
            let current_authority = test_authority(component, std::slice::from_ref(&current));
            let projection = current_authority
                .component_projection(component_projection_contract(component))
                .expect("current component projection");
            let outcome =
                publish_managed_component_effect(lease, projection, component, vec![current])
                    .await
                    .expect("settle prior and publish current transaction");
            let ManagedComponentLifecycleOutcome::Committed(receipt) = outcome else {
                panic!("current replacement must commit");
            };
            let lease = receipt.into_lease();

            lease.revalidate().expect("returned current lease");
            assert_eq!(
                fs::read(
                    temporary
                        .path()
                        .join(component_root_name(component))
                        .join(path),
                )
                .unwrap(),
                b"current-component"
            );
            assert_component_lane_settled(&temporary, component);
        }
    }

    #[tokio::test]
    async fn sparse_sources_keep_projection_slots_across_shard_boundary() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let expected = (0_usize..257)
            .map(|index| {
                test_source(
                    &format!("org/example/{index:03}.jar"),
                    if index.is_multiple_of(2) {
                        ManagedComponentArtifactKind::Library
                    } else {
                        ManagedComponentArtifactKind::NativeLibrary
                    },
                    format!("source-{index:03}").into_bytes(),
                )
            })
            .collect::<Vec<_>>();
        for source in &expected[..255] {
            let canonical = source
                .identity
                .relative_path
                .join_under(&temporary.path().join("libraries"));
            fs::create_dir_all(canonical.parent().unwrap()).unwrap();
            fs::write(canonical, &source.bytes).unwrap();
        }
        let authority = test_authority(ManagedComponentKind::Libraries, &expected);
        let sparse = vec![expected[256].clone(), expected[255].clone()];
        let candidate = prepare_component_intent(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            sparse,
        )
        .await
        .expect("prepared sparse Libraries intent candidate");
        let lane = temporary.path().join(".axial-publication/libraries");

        assert!(!lane.join("staging/000000/000").exists());
        assert!(lane.join("staging/000000/255").is_file());
        assert!(lane.join("staging/000001/000").is_file());
        assert_eq!(
            fs::read_dir(lane.join("staging/000000")).unwrap().count(),
            1
        );
        assert_eq!(
            fs::read_dir(lane.join("staging/000001")).unwrap().count(),
            1
        );
        assert!(lane.join("table/000000.tbl").is_file());
        assert!(lane.join("table/000001.tbl").is_file());
        assert!(!lane.join(COMPONENT_INTENT_FILE).exists());

        let prepared = candidate
            .publish_intent()
            .unwrap_or_else(|_| panic!("durable Libraries intent"));
        assert!(lane.join(COMPONENT_INTENT_FILE).is_file());
        drop(prepared);
    }

    #[tokio::test]
    async fn exact_prior_sources_refuse_late_conflicts_and_preserve_replay_policy() {
        use crate::download::library_source::{
            LibraryComponentSourceKind, RetainedLibraryComponentSource,
        };

        let payload = b"authenticated-library";
        for (strict, prior) in [
            (true, None),
            (true, Some(payload.as_slice())),
            (false, Some(b"foreign-library".as_slice())),
            (true, Some(b"foreign-library".as_slice())),
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
            let path = PortableRelativePath::new("fml/library.jar").unwrap();
            let sha1: [u8; 20] = Sha1::digest(payload).into();
            let source = RetainedLibraryComponentSource::from_authenticated_local_bytes(
                path.clone(),
                LibraryComponentSourceKind::Library,
                payload.to_vec(),
                payload.len() as u64,
                sha1,
            )
            .unwrap();
            let source = if strict {
                source.require_exact_prior()
            } else {
                source
            };
            let replay = source.retained_replay();
            drop(source);
            let authority = PendingKnownGoodInstallAuthority::component_for_test([(
                KnownGoodRoot::Libraries,
                path.as_str().to_owned(),
                KnownGoodArtifactKind::Library,
                sha1,
                payload.len() as u64,
            )]);
            let lease = test_lease(&temporary).await;
            assert!(matches!(
                plan_component_canonical_path(lease.root(), ManagedComponentKind::Libraries, &path)
                    .unwrap()
                    .observe()
                    .unwrap(),
                ComponentCanonicalObservation::Absent
            ));
            let canonical = path.join_under(&temporary.path().join("libraries"));
            if let Some(bytes) = prior {
                fs::create_dir_all(canonical.parent().unwrap()).unwrap();
                fs::write(&canonical, bytes).unwrap();
            }
            let result = publish_managed_component_effect(
                lease,
                authority
                    .component_projection(ManagedKnownGoodComponent::Libraries)
                    .unwrap(),
                ManagedComponentKind::Libraries,
                vec![replay],
            )
            .await;
            let refused = matches!(
                &result,
                Err(ComponentLifecycleError::Prepare(
                    PrepareComponentIntentError::CanonicalChanged
                ))
            );
            let committed = matches!(&result, Ok(ManagedComponentLifecycleOutcome::Committed(_)));
            drop(result);
            if strict && prior.is_some_and(|bytes| bytes != payload) {
                assert!(refused, "strict source accepted a differing late arrival");
                assert_eq!(fs::read(&canonical).unwrap(), prior.unwrap());
                assert_component_lane_absent(&temporary, ManagedComponentKind::Libraries);
            } else {
                assert!(committed, "permitted source publication did not commit");
                assert_eq!(fs::read(&canonical).unwrap(), payload);
                if prior == Some(payload.as_slice()) {
                    assert_component_lane_absent(&temporary, ManagedComponentKind::Libraries);
                } else {
                    assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
                }
            }
        }
    }

    #[tokio::test]
    async fn supplied_exact_source_is_dropped_while_replacement_is_staged() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let (exact, exact_events) = tracked_test_source(
            "org/example/a.jar",
            ManagedComponentArtifactKind::Library,
            b"exact-prior".to_vec(),
        );
        let (replacement, replacement_events) = tracked_test_source(
            "org/example/b.jar",
            ManagedComponentArtifactKind::NativeLibrary,
            b"replacement".to_vec(),
        );
        fs::create_dir_all(temporary.path().join("libraries/org/example")).unwrap();
        fs::write(
            temporary.path().join("libraries/org/example/a.jar"),
            &exact.bytes,
        )
        .unwrap();
        fs::write(
            temporary.path().join("libraries/org/example/b.jar"),
            b"wrong-prior",
        )
        .unwrap();
        let sources = vec![exact, replacement];
        let authority = test_authority(ManagedComponentKind::Libraries, &sources);
        let candidate = prepare_component_intent(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            sources,
        )
        .await
        .expect("prepared mixed-prior candidate");
        let lane = temporary.path().join(".axial-publication/libraries");
        let staging = lane.join("staging/000000");
        let quarantine = lane.join("quarantine/000000");
        let shard = decode_component_table_shard(
            &fs::read(lane.join("table/000000.tbl")).expect("durable table shard"),
        )
        .expect("decoded table shard");

        assert!(!staging.join("000").exists());
        assert!(staging.join("001").is_file());
        assert_eq!(fs::read_dir(quarantine).unwrap().count(), 0);
        assert!(shard.rows[0].prior_is_final());
        assert!(!shard.rows[1].prior_is_final());
        assert_eq!(shard.rows[0].first_created_depth, None);
        assert_eq!(shard.rows[1].first_created_depth, None);
        assert_eq!(exact_events.staged.load(Ordering::SeqCst), 0);
        assert_eq!(exact_events.dropped.load(Ordering::SeqCst), 1);
        assert_eq!(replacement_events.staged.load(Ordering::SeqCst), 1);
        assert_eq!(replacement_events.dropped.load(Ordering::SeqCst), 1);
        drop(candidate);
    }

    #[tokio::test]
    async fn exact_inherited_projection_prepares_with_zero_sources() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let expected = vec![
            test_source(
                "org/example/a.jar",
                ManagedComponentArtifactKind::Library,
                b"exact-a".to_vec(),
            ),
            test_source(
                "org/example/b.jar",
                ManagedComponentArtifactKind::NativeLibrary,
                b"exact-b".to_vec(),
            ),
        ];
        for source in &expected {
            let canonical = source
                .identity
                .relative_path
                .join_under(&temporary.path().join("libraries"));
            fs::create_dir_all(canonical.parent().unwrap()).unwrap();
            fs::write(canonical, &source.bytes).unwrap();
        }
        let authority = test_authority(ManagedComponentKind::Libraries, &expected);

        let candidate = prepare_component_intent::<TestSource>(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            Vec::new(),
        )
        .await
        .expect("exact inherited rows need no retained sources");
        let lane = temporary.path().join(".axial-publication/libraries");
        let shard = decode_component_table_shard(
            &fs::read(lane.join("table/000000.tbl")).expect("durable table shard"),
        )
        .expect("decoded table shard");

        assert!(
            fs::read_dir(lane.join("staging/000000"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(shard.rows.iter().all(ComponentTableRow::prior_is_final));
        drop(candidate);
    }

    #[tokio::test]
    async fn missing_non_exact_source_is_rejected_before_lane_creation() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let expected = vec![test_source(
            "org/example/missing.jar",
            ManagedComponentArtifactKind::Library,
            b"required-source".to_vec(),
        )];
        let authority = test_authority(ManagedComponentKind::Libraries, &expected);

        let error = match prepare_component_intent::<TestSource>(
            test_lease(&temporary).await,
            &authority,
            ManagedComponentKind::Libraries,
            Vec::new(),
        )
        .await
        {
            Err(error) => error,
            Ok(_) => panic!("missing non-exact source was accepted"),
        };

        assert!(matches!(error, PrepareComponentIntentError::SourceSet));
        assert!(
            !temporary
                .path()
                .join(".axial-publication/libraries")
                .exists()
        );
    }

    #[tokio::test]
    async fn sparse_mixed_projection_stages_only_non_exact_sources() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let (first_kind, second_kind) = component_test_kinds(component);
            let paths = match component {
                ManagedComponentKind::Libraries => [
                    "org/example/a.jar",
                    "org/example/b.jar",
                    "org/example/c.jar",
                ],
                ManagedComponentKind::Assets => {
                    ["indexes/a.json", "objects/ab/ab01", "objects/cd/cd02"]
                }
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let expected = vec![
                test_source(paths[0], first_kind, b"exact-a".to_vec()),
                test_source(paths[1], second_kind, b"replacement-b".to_vec()),
                test_source(paths[2], second_kind, b"missing-c".to_vec()),
            ];
            let canonical_root = temporary.path().join(component_root_name(component));
            for (path, bytes) in [
                (paths[0], expected[0].bytes.as_slice()),
                (paths[1], b"wrong-b".as_slice()),
            ] {
                let canonical = canonical_root.join(path);
                fs::create_dir_all(canonical.parent().unwrap()).unwrap();
                fs::write(canonical, bytes).unwrap();
            }
            let authority = test_authority(component, &expected);
            let sparse = vec![expected[2].clone(), expected[1].clone()];

            let candidate = prepare_component_intent(
                test_lease(&temporary).await,
                &authority,
                component,
                sparse,
            )
            .await
            .expect("sparse mixed component projection");
            let lane = temporary
                .path()
                .join(".axial-publication")
                .join(component_root_name(component));
            let staging = lane.join("staging/000000");
            let shard = decode_component_table_shard(
                &fs::read(lane.join("table/000000.tbl")).expect("durable table shard"),
            )
            .expect("decoded table shard");

            assert!(!staging.join("000").exists());
            assert_eq!(fs::read(staging.join("001")).unwrap(), b"replacement-b");
            assert_eq!(fs::read(staging.join("002")).unwrap(), b"missing-c");
            assert!(shard.rows[0].prior_is_final());
            assert!(!shard.rows[1].prior_is_final());
            assert!(shard.rows[2].prior.is_none());
            drop(candidate);
        }
    }

    #[tokio::test]
    async fn mixed_component_publication_keeps_inherited_and_publishes_fresh() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let inherited = test_source(
            "org/example/inherited.jar",
            ManagedComponentArtifactKind::Library,
            b"inherited-exact-component".to_vec(),
        );
        let fresh = test_source(
            "org/example/fresh.jar",
            ManagedComponentArtifactKind::NativeLibrary,
            b"fresh-component-with-distinct-content".to_vec(),
        );
        let fresh_identity = fresh.identity.clone();
        let canonical = inherited
            .identity
            .relative_path
            .join_under(&temporary.path().join("libraries"));
        fs::create_dir_all(canonical.parent().expect("canonical parent")).unwrap();
        fs::write(&canonical, &inherited.bytes).unwrap();
        let authority = test_authority(
            ManagedComponentKind::Libraries,
            &[inherited.clone(), fresh.clone()],
        );
        let projection = authority
            .component_projection(ManagedKnownGoodComponent::Libraries)
            .expect("mixed component projection");
        let lease = test_lease(&temporary).await;

        let outcome = publish_managed_component_effect(
            lease,
            projection,
            ManagedComponentKind::Libraries,
            vec![fresh],
        )
        .await
        .expect("mixed component publication");

        assert!(matches!(
            outcome,
            ManagedComponentLifecycleOutcome::Committed(_)
        ));
        assert_eq!(fs::read(canonical).unwrap(), inherited.bytes);
        assert_eq!(
            fs::read(
                fresh_identity
                    .relative_path
                    .join_under(&temporary.path().join("libraries"))
            )
            .unwrap(),
            b"fresh-component-with-distinct-content"
        );
        assert_component_lane_settled(&temporary, ManagedComponentKind::Libraries);
    }

    #[tokio::test]
    async fn prepared_candidate_rejects_same_identity_same_size_content_mutation() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let (candidate, inherited_path, inherited_bytes) =
            prepared_mixed_candidate(&temporary).await;
        let canonical = inherited_path.join_under(&temporary.path().join("libraries"));
        let before = observed_identity(&temporary, &inherited_path);
        let mutated = vec![b'x'; inherited_bytes.len()];

        fs::write(&canonical, &mutated).expect("mutate canonical in place");
        assert_eq!(observed_identity(&temporary, &inherited_path), before);

        assert!(matches!(
            candidate.publish_intent(),
            Err(ComponentIntentPublishFailure::BeforePromotion { .. })
        ));
        assert!(
            !temporary
                .path()
                .join(".axial-publication/libraries/intent.bin")
                .exists()
        );
        assert_eq!(fs::read(canonical).unwrap(), mutated);
    }

    #[tokio::test]
    async fn prepared_candidate_rejects_exact_content_identity_replacement() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let (candidate, inherited_path, inherited_bytes) =
            prepared_mixed_candidate(&temporary).await;
        let canonical = inherited_path.join_under(&temporary.path().join("libraries"));
        let displaced = canonical.with_extension("saved");
        let before = observed_identity(&temporary, &inherited_path);

        fs::rename(&canonical, &displaced).expect("retain original identity");
        fs::write(&canonical, &inherited_bytes).expect("replace canonical with exact bytes");
        assert_ne!(observed_identity(&temporary, &inherited_path), before);

        assert!(matches!(
            candidate.publish_intent(),
            Err(ComponentIntentPublishFailure::BeforePromotion { .. })
        ));
        assert!(
            !temporary
                .path()
                .join(".axial-publication/libraries/intent.bin")
                .exists()
        );
        assert_eq!(fs::read(canonical).unwrap(), inherited_bytes);
        assert!(displaced.is_file());
    }

    #[tokio::test]
    async fn zero_byte_asset_source_uses_authenticated_create_new_staging() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
        let source = test_source(
            "objects/da/da39a3ee5e6b4b0d3255bfef95601890afd80709",
            ManagedComponentArtifactKind::AssetObject,
            Vec::new(),
        );
        let authority = test_authority(ManagedComponentKind::Assets, std::slice::from_ref(&source));

        let projection = authority
            .component_projection(ManagedKnownGoodComponent::Assets)
            .expect("Assets projection");
        let outcome = publish_managed_component_effect(
            test_lease(&temporary).await,
            projection,
            ManagedComponentKind::Assets,
            vec![source],
        )
        .await
        .expect("zero-byte AssetObject publication");
        let ManagedComponentLifecycleOutcome::Committed(receipt) = outcome else {
            panic!("zero-byte AssetObject must commit");
        };
        let lease = receipt.into_lease();

        lease.revalidate().expect("returned Assets lease");
        assert_eq!(
            fs::metadata(
                temporary
                    .path()
                    .join("assets/objects/da/da39a3ee5e6b4b0d3255bfef95601890afd80709"),
            )
            .expect("zero-byte AssetObject")
            .len(),
            0
        );
        assert_component_lane_settled(&temporary, ManagedComponentKind::Assets);
    }

    #[tokio::test]
    async fn empty_projection_prepares_zero_shards_and_buckets() {
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let other_component = match component {
                ManagedComponentKind::Libraries => ManagedComponentKind::Assets,
                ManagedComponentKind::Assets => ManagedComponentKind::Libraries,
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let (other_kind, _) = component_test_kinds(other_component);
            let other_source = test_source(
                match other_component {
                    ManagedComponentKind::Libraries => "org/example/other.jar",
                    ManagedComponentKind::Assets => "indexes/other.json",
                    ManagedComponentKind::VersionBundle => {
                        unreachable!("component tests cover libraries and assets")
                    }
                },
                other_kind,
                b"other-component".to_vec(),
            );
            let authority = test_authority(other_component, &[other_source]);
            let candidate = prepare_component_intent::<TestSource>(
                test_lease(&temporary).await,
                &authority,
                component,
                Vec::new(),
            )
            .await
            .expect("empty component candidate");
            let lane = temporary
                .path()
                .join(".axial-publication")
                .join(component_root_name(component));

            assert_eq!(fs::read_dir(lane.join("table")).unwrap().count(), 0);
            assert_eq!(fs::read_dir(lane.join("staging")).unwrap().count(), 0);
            assert_eq!(fs::read_dir(lane.join("quarantine")).unwrap().count(), 0);
            let prepared = candidate
                .publish_intent()
                .unwrap_or_else(|_| panic!("empty durable intent"));
            assert!(lane.join(COMPONENT_INTENT_FILE).is_file());
            let other = component_root_name(other_component);
            assert!(
                !temporary
                    .path()
                    .join(".axial-publication")
                    .join(other)
                    .exists()
            );
            drop(prepared);
        }
    }

    #[tokio::test]
    async fn duplicate_foreign_and_mismatched_sources_are_preeffect() {
        enum Mutation {
            Missing,
            Extra,
            Duplicate,
            PortableAlias,
            Kind,
            Size,
            Sha1,
        }
        for component in [
            ManagedComponentKind::Libraries,
            ManagedComponentKind::Assets,
        ] {
            for mutation in [
                Mutation::Missing,
                Mutation::Extra,
                Mutation::Duplicate,
                Mutation::PortableAlias,
                Mutation::Kind,
                Mutation::Size,
                Mutation::Sha1,
            ] {
                let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
                let (first_kind, second_kind) = component_test_kinds(component);
                let paths = match component {
                    ManagedComponentKind::Libraries => [
                        "org/example/a.jar",
                        "org/example/b.jar",
                        "org/example/c.jar",
                    ],
                    ManagedComponentKind::Assets => {
                        ["indexes/a.json", "objects/ab/ab01", "objects/cd/cd02"]
                    }
                    ManagedComponentKind::VersionBundle => {
                        unreachable!("component tests cover libraries and assets")
                    }
                };
                let expected = vec![
                    test_source(paths[0], first_kind, b"source-a".to_vec()),
                    test_source(paths[1], second_kind, b"source-b".to_vec()),
                ];
                let authority = test_authority(component, &expected);
                let mut sources = expected;
                match mutation {
                    Mutation::Missing => {
                        sources.pop();
                    }
                    Mutation::Extra => {
                        sources.push(test_source(paths[2], second_kind, b"source-c".to_vec()))
                    }
                    Mutation::Duplicate => {
                        sources[1] = sources[0].clone();
                    }
                    Mutation::PortableAlias => {
                        let alias = match component {
                            ManagedComponentKind::Libraries => "Org/example/a.jar",
                            ManagedComponentKind::Assets => "Indexes/a.json",
                            ManagedComponentKind::VersionBundle => {
                                unreachable!("component tests cover libraries and assets")
                            }
                        };
                        sources[0].identity.relative_path =
                            PortableRelativePath::new(alias).expect("portable alias source path");
                    }
                    Mutation::Kind => {
                        sources[0].identity.kind = match component {
                            ManagedComponentKind::Libraries => {
                                ManagedComponentArtifactKind::AssetIndex
                            }
                            ManagedComponentKind::Assets => ManagedComponentArtifactKind::Library,
                            ManagedComponentKind::VersionBundle => {
                                unreachable!("component tests cover libraries and assets")
                            }
                        };
                    }
                    Mutation::Size => {
                        sources[0].identity.size += 1;
                    }
                    Mutation::Sha1 => {
                        sources[0].identity.sha1[0] ^= 0xff;
                    }
                }

                let error = match prepare_component_intent(
                    test_lease(&temporary).await,
                    &authority,
                    component,
                    sources,
                )
                .await
                {
                    Err(error) => error,
                    Ok(_) => panic!("source bijection mismatch must fail"),
                };
                assert!(matches!(error, PrepareComponentIntentError::SourceSet));
                assert_no_component_lanes(&temporary);
            }
        }
    }

    #[tokio::test]
    async fn cross_root_and_component_kind_inputs_are_rejected_before_effects() {
        for (component, wrong_root, source) in [
            (
                ManagedComponentKind::Libraries,
                KnownGoodRoot::Assets,
                test_source(
                    "org/example/wrong.jar",
                    ManagedComponentArtifactKind::Library,
                    b"wrong-library-root".to_vec(),
                ),
            ),
            (
                ManagedComponentKind::Assets,
                KnownGoodRoot::Libraries,
                test_source(
                    "objects/ab/ab01",
                    ManagedComponentArtifactKind::AssetObject,
                    b"wrong-asset-root".to_vec(),
                ),
            ),
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let known_good_kind = match source.identity.kind {
                ManagedComponentArtifactKind::Library => KnownGoodArtifactKind::Library,
                ManagedComponentArtifactKind::NativeLibrary => KnownGoodArtifactKind::NativeLibrary,
                ManagedComponentArtifactKind::AssetIndex => KnownGoodArtifactKind::AssetIndex,
                ManagedComponentArtifactKind::AssetObject => KnownGoodArtifactKind::AssetObject,
                ManagedComponentArtifactKind::VersionMetadata => {
                    KnownGoodArtifactKind::VersionMetadata
                }
                ManagedComponentArtifactKind::ClientJar => KnownGoodArtifactKind::ClientJar,
                ManagedComponentArtifactKind::LogConfig => KnownGoodArtifactKind::LogConfig,
            };
            let authority = PendingKnownGoodInstallAuthority::component_for_test([(
                wrong_root,
                source.identity.relative_path.as_str().to_string(),
                known_good_kind,
                source.identity.sha1,
                source.identity.size,
            )]);

            let error = match prepare_component_intent(
                test_lease(&temporary).await,
                &authority,
                component,
                vec![source],
            )
            .await
            {
                Err(error) => error,
                Ok(_) => panic!("cross-root component input must fail"),
            };

            assert!(matches!(error, PrepareComponentIntentError::Projection));
            assert_no_component_lanes(&temporary);
        }

        for (component, source) in [
            (
                ManagedComponentKind::Libraries,
                test_source(
                    "objects/ab/ab01",
                    ManagedComponentArtifactKind::AssetObject,
                    b"asset-as-library".to_vec(),
                ),
            ),
            (
                ManagedComponentKind::Assets,
                test_source(
                    "org/example/library.jar",
                    ManagedComponentArtifactKind::Library,
                    b"library-as-asset".to_vec(),
                ),
            ),
        ] {
            let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("test root");
            let other = match component {
                ManagedComponentKind::Libraries => ManagedComponentKind::Assets,
                ManagedComponentKind::Assets => ManagedComponentKind::Libraries,
                ManagedComponentKind::VersionBundle => {
                    unreachable!("component tests cover libraries and assets")
                }
            };
            let authority = test_authority(other, std::slice::from_ref(&source));
            let error = match prepare_component_intent(
                test_lease(&temporary).await,
                &authority,
                component,
                vec![source],
            )
            .await
            {
                Err(error) => error,
                Ok(_) => panic!("cross-component source kind must fail"),
            };

            assert!(matches!(error, PrepareComponentIntentError::SourceSet));
            assert_no_component_lanes(&temporary);
        }
    }
}
