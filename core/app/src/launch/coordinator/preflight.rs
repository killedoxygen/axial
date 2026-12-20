use super::*;
use std::time::Instant;

pub(crate) struct PreflightProjection {
    pub(super) current: Option<Arc<PreflightArtifacts>>,
    pub(super) inventories: Option<Arc<Mutex<Vec<Arc<PreflightInventory>>>>>,
    pub(super) budget: Arc<Mutex<InventoryBudget>>,
    pub(super) scan: Option<Result<Arc<crate::catalog::InstalledSnapshot>, LaunchError>>,
    pub(super) finalize_scan: bool,
    pub(super) context: Result<(CapturedSelection, u64), LaunchError>,
    pub(super) host: Arc<crate::launch::resources::HostResources>,
    pub(super) diagnostics: bool,
    pub(crate) inspection: Inspection,
    pub(super) installs: InstallQueue,
    pub(super) runtimes: RuntimeProjection,
    /// Exact account credential revisions this projection already verified;
    /// their secure heads are rechecked once before publication.
    pub(super) credentials: Arc<Mutex<Vec<CapturedAccount>>>,
}

impl PreflightProjection {
    pub(crate) fn versions(&self) -> &[axial_minecraft::VersionEntry] {
        self.scan
            .as_ref()
            .and_then(|scan| scan.as_ref().ok())
            .map(|scan| scan.versions())
            .unwrap_or_default()
    }
}

impl Drop for PreflightProjection {
    fn drop(&mut self) {
        drop(self.current.take());
        drop(self.inventories.take());
        drop(self.scan.take());
        // Admission refusal can release proof without a task-completion wake.
        self.installs.resume_queued();
    }
}

pub(super) struct PreflightArtifacts {
    pub(super) inventory: Arc<PreflightInventory>,
    pub(super) version: Arc<axial_minecraft::VersionJson>,
}

pub(super) struct PreflightInventory {
    pub(super) pin: GenerationPin,
    pub(super) _lease: ExclusionLease,
    pub(super) bundle: axial_minecraft::VersionBundleReadGuard,
    pub(super) evidence: Arc<InventoryEvidence>,
}

/// Runs a readiness proof on a blocking thread under the install queue's
/// owner without waiting; unavailable capacity refuses as `AtCapacity`.
async fn try_readiness_proof<T: Send + 'static>(
    work: axial_resource::PhysicalWorkOwner,
    stage: &'static str,
    proof: impl FnOnce(&axial_resource::PhysicalWorkParallelism) -> Result<T, LaunchError>
    + Send
    + 'static,
) -> Result<T, LaunchError> {
    tokio::task::spawn_blocking(move || {
        work.try_run_inline_parallel(
            axial_resource::PhysicalWorkRequest::foreground(
                axial_resource::PhysicalIoClass::Read,
                0,
            ),
            proof,
        )
        .map_err(|error| {
            install_read_error(crate::install::artifacts::inspection_capacity(
                &work, error, stage,
            ))
        })?
    })
    .await
    .map_err(|_| LaunchError::PreparationFailed)?
}

#[derive(Clone, Debug, Serialize)]
pub struct LaunchPreflight {
    pub instance_id: InstanceId,
    pub launchable: bool,
    #[serde(skip)]
    pub(crate) quick_play: bool,
    pub error: Option<LaunchErrorResponse>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<PreflightDiagnostics>,
}

impl LaunchPreflight {
    pub(crate) fn refused(instance_id: InstanceId, error: LaunchError) -> Self {
        Self {
            instance_id,
            launchable: false,
            quick_play: false,
            error: Some(error.into()),
            diagnostics: None,
        }
    }
}

/// Safe facts from a completed diagnostic observation, not launch authority.
#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightDiagnostics {
    pub status: PreflightStatus,
    pub memory: PreflightMemory,
    pub overrides: PreflightOverrides,
    pub readiness: PreflightReadiness,
    pub resource_budget: PreflightResourceBudget,
}

#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PreflightStatus {
    Ready,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightMemory {
    pub max_memory_mb: i32,
    pub min_memory_mb: i32,
    pub source: crate::launch::resources::HeapSource,
    pub min_clamped: bool,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightOverrides {
    pub java: PreflightOverride,
    pub preset: PreflightOverride,
    pub raw_jvm_args: PreflightOverride,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightOverride {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<OverrideOrigin>,
}

impl From<Option<OverrideOrigin>> for PreflightOverride {
    fn from(origin: Option<OverrideOrigin>) -> Self {
        Self {
            present: origin.is_some(),
            origin,
        }
    }
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightReadiness {
    pub launchable: bool,
    pub reasons: Vec<PreflightReadinessReason>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightReadinessReason {
    pub id: PreflightReadinessReasonId,
    pub severity: PreflightReadinessSeverity,
    pub message: &'static str,
}

#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PreflightReadinessReasonId {
    ClientJarMissing,
    ClientJarCorrupt,
    VersionJsonMissing,
    LibrariesMissing,
    LibrariesCorrupt,
    AssetIndexMissing,
    AssetIndexCorrupt,
    JavaOverrideMissing,
    ManagedRuntimeMissing,
    IncompleteInstall,
    InstalledVersionsDegraded,
}

#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PreflightReadinessSeverity {
    Blocking,
    Recoverable,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct PreflightResourceBudget {
    pub active_session_count: usize,
    pub active_install_count: usize,
    pub active_memory_allocation_mb: u64,
    pub requested_memory_mb: Option<i32>,
    pub estimated_remaining_memory_mb: Option<i64>,
    pub memory_pressure: bool,
    pub cpu_pressure: bool,
    pub install_pressure: bool,
    pub disk_pressure: bool,
}

impl PreflightDiagnostics {
    pub(super) fn from_capture(
        settings: &EffectiveLaunchSettings,
        heap: crate::launch::resources::HeapDecision,
        budget: crate::launch::reports::LaunchProofResourceBudget,
        readiness: PreflightReadiness,
    ) -> Self {
        Self {
            status: PreflightStatus::Ready,
            memory: {
                let (max_memory_mb, min_memory_mb, min_clamped) = settings.heap_bounds(heap.max_mb);
                PreflightMemory {
                    max_memory_mb,
                    min_memory_mb,
                    source: heap.source,
                    min_clamped,
                }
            },
            overrides: PreflightOverrides {
                java: settings.java_override_origin.into(),
                preset: settings.preset_override_origin.into(),
                raw_jvm_args: settings.raw_jvm_args_origin.into(),
            },
            readiness,
            resource_budget: PreflightResourceBudget {
                active_session_count: budget.active_session_count,
                active_install_count: budget.active_install_count,
                active_memory_allocation_mb: budget.active_memory_allocation_mb,
                requested_memory_mb: budget.requested_memory_mb,
                estimated_remaining_memory_mb: budget.estimated_remaining_memory_mb,
                memory_pressure: budget.memory_pressure,
                cpu_pressure: budget.cpu_pressure,
                install_pressure: budget.install_pressure,
                disk_pressure: budget.disk_pressure,
            },
        }
    }
}

impl LaunchCoordinator {
    pub async fn destinations(
        &self,
        id: InstanceId,
        version: String,
    ) -> Vec<crate::launch::QuickPlay> {
        let instances = self.instances.clone();
        let intents = self.intents.clone();
        let Ok(task) = self.tasks.try_observe((), move |_| async move {
            tokio::task::spawn_blocking(move || {
                let admitted = instances.admit_read(&id).ok()?;
                let record = admitted.record();
                if record.instance.version_id != version {
                    return None;
                }
                let mut targets = intents
                    .recent_targets(
                        &id,
                        &version,
                        &record.library_id,
                        record.directory_receipt.as_deref()?,
                    )
                    .ok()?;
                targets.retain(|target| target.prepare(admitted.game_directory()).is_ok());
                let current = admitted.validate_current().ok()?;
                (current.revision == record.revision).then_some(targets)
            })
            .await
            .ok()
            .flatten()
        }) else {
            return Vec::new();
        };
        task.join().await.ok().flatten().unwrap_or_default()
    }

    /// Prepare verified inputs, bounded managed natives and an already-installed JVM.
    /// No account reads, installation, external executables or launch authority.
    /// Return a retry delay in milliseconds only for transient contention.
    pub async fn warm(&self, id: InstanceId) -> Option<u32> {
        const AFTER_PRESSURE_MS: u32 = 2_250;
        use crate::launch::resources::{capture_host, preparation_headroom};
        let work = axial_resource::process_physical_work();
        if work.activity().count != 0
            || work.under_pressure()
            || self.installs.active_count() != 0
            || work
                .snapshot(axial_resource::PhysicalWorkClass::Background)
                .active_admissions
                != 0
            || preparation_headroom(&capture_host()) != Some(true)
        {
            return Some(AFTER_PRESSURE_MS);
        }
        let instances = self.instances.clone();
        let coordinator = self.clone();
        if let Ok(task) = self.tasks.try_observe((), move |cancel| async move {
            let Ok(admitted) = instances.admit_read(&id) else {
                return;
            };
            let pin = admitted.game_directory().pin();
            let Ok(_read) = instances.exclusions().try_acquire_read_artifacts(
                std::iter::empty::<String>(),
                [crate::install::queue::library_artifact(
                    &pin.library_id().to_string(),
                )],
            ) else {
                return;
            };
            let Ok(operation) = pin.managed_library() else {
                return;
            };
            let Ok(_bundle) = axial_minecraft::VersionBundleReadGuard::acquire(&operation) else {
                return;
            };
            let instance = &admitted.record().instance;
            let Ok(global) = coordinator.settings.current() else {
                return;
            };
            let Ok(settings) = instance.settings.effective(&global) else {
                return;
            };
            let supports_bridge = |version: &axial_minecraft::VersionJson| {
                crate::launch::integration::supports_bridge(
                    &instance.minecraft_version,
                    &instance.loader_key,
                    version,
                    &settings,
                )
            };
            let Some((required, eligible)) = coordinator
                .installs
                .warm_version(
                    pin,
                    &instance.version_id,
                    &instance.minecraft_version,
                    supports_bridge,
                )
                .await
            else {
                return;
            };
            if cancel.is_cancelled()
                || !settings.java_path.is_empty()
                || work.activity().count != 0
                || work.under_pressure()
                || coordinator.installs.active_count() != 0
            {
                return;
            }
            let root = pin.read_projection();
            let guards = (_bundle, _read, admitted);
            let natives = if let (Some(installed), Ok(root)) = (eligible, root) {
                // Publication is owned work. A lost warm request or a racing
                // shutdown cannot detach a generated directory from settlement.
                let retention = coordinator.installs.natives();
                let environment = crate::launch::plan::environment(
                    settings.window_width > 0 && settings.window_height > 0,
                );
                coordinator
                    .tasks
                    .try_spawn(guards, move |cancel| async move {
                        if cancel.is_cancelled() {
                            return;
                        }
                        if let Ok(Some(prepared)) = installed
                            .prepare_natives(
                                &operation,
                                &root,
                                &environment,
                                Some(retention),
                                crate::install::vanilla::NativeUse::WarmBridge,
                            )
                            .await
                        {
                            crate::launch::prepare::settle_natives(Some(Arc::new(prepared))).await;
                        }
                    })
                    .ok()
            } else {
                drop(guards);
                None
            };
            let _ = coordinator
                .runtime_discovery(&settings, &required)
                .select(&required, "", &cancel)
                .await;
            if let Some(task) = natives {
                let _ = task.join().await;
            }
        }) {
            let _ = task.join().await;
        }
        axial_resource::process_physical_work()
            .under_pressure()
            .then_some(AFTER_PRESSURE_MS)
    }

    /// Read-only readiness with an owned Java diagnostic probe, never game
    /// launch or native extraction. It does not reserve the instance while probing.
    pub async fn preflight(&self, id: InstanceId) -> LaunchPreflight {
        let mut projection = self.preflight_projection(None, InventoryBudget::projection());
        projection.diagnostics = true;
        projection.finalize_scan = true;
        self.preflight_with_projection(id, &mut projection).await
    }

    pub(crate) fn preflight_projection(
        &self,
        scan: Option<Arc<crate::catalog::InstalledSnapshot>>,
        budget: InventoryBudget,
    ) -> PreflightProjection {
        let budget = Arc::new(Mutex::new(budget));
        PreflightProjection {
            current: None,
            inventories: Some(Arc::new(Mutex::new(Vec::new()))),
            budget: budget.clone(),
            scan: scan.map(Ok),
            finalize_scan: false,
            context: (|| {
                Ok((
                    CapturedSelection::capture(&self.accounts)
                        .map_err(|_| LaunchError::AccountUnavailable)?,
                    self.settings
                        .current()
                        .map_err(|_| LaunchError::SettingsChanged)?
                        .revision,
                ))
            })(),
            host: Arc::new(crate::launch::resources::capture_host()),
            diagnostics: false,
            inspection: Inspection::Reverified,
            installs: self.installs.clone(),
            runtimes: RuntimeProjection::new(budget.clone()),
            credentials: Arc::default(),
        }
    }

    pub(crate) async fn preflight_with_projection(
        &self,
        id: InstanceId,
        projection: &mut PreflightProjection,
    ) -> LaunchPreflight {
        self.check_preflight(&id, projection)
            .await
            .unwrap_or_else(|error| LaunchPreflight::refused(id, error))
    }

    pub(crate) async fn finish_preflight_projection(
        &self,
        projection: &PreflightProjection,
    ) -> Result<(), LaunchError> {
        let Some(scan) = projection.scan.clone() else {
            return Ok(());
        };
        let scan = scan?;
        let inventories = projection
            .inventories
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .clone();
        let checks = inventories
            .iter()
            .try_fold(scan.entry_count(), |sum, inventory| {
                sum.checked_add(inventory.evidence.entry_count())
                    .ok_or(LaunchError::AtCapacity)
            })?;
        projection
            .budget
            .lock()
            .unwrap()
            .reserve_checks(checks)
            .map_err(install_read_error)?;
        let coordinator = self.clone();
        self.tasks
            .try_observe((scan.clone(), inventories.clone()), move |_| async move {
                coordinator.revalidate_scan(scan).await?;
                let started = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
                let inventory_count = inventories.len();
                axial_resource::process_physical_work()
                    .admit(axial_resource::PhysicalWorkRequest::foreground(
                        axial_resource::PhysicalIoClass::Metadata,
                        0,
                    ))
                    .await
                    .map_err(|_| LaunchError::AtCapacity)?
                    .run_parallel(move |_, workers| {
                        for inventory in &inventories {
                            inventory
                                .bundle
                                .revalidate()
                                .map_err(|_| LaunchError::LibraryUnavailable)?;
                        }
                        let evidence = inventories.iter().map(|item| item.evidence.as_ref());
                        InventoryEvidence::revalidate_group(evidence, &workers)
                            .map_err(|_| LaunchError::LibraryUnavailable)
                    })
                    .await
                    .map_err(|_| LaunchError::PreparationFailed)??;
                if let Some(started) = started {
                    tracing::debug!(
                        stage = "readiness_inventories", inventories = inventory_count,
                        elapsed_us = %started.elapsed().as_micros(),
                        "Retained readiness inventories revalidated."
                    );
                }
                Ok::<_, LaunchError>(())
            })
            .map_err(|cause| {
                tracing::debug!(
                    stage = "readiness_finalization_task",
                    ?cause,
                    "Launch readiness admission refused."
                );
                LaunchError::AtCapacity
            })?
            .join()
            .await
            .map_err(|_| LaunchError::PreparationFailed)??;
        projection
            .runtimes
            .revalidate()
            .await
            .map_err(runtime_error)?;
        let context_started = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
        let verified = projection.credentials.lock().unwrap().clone();
        for account in &verified {
            self.auth
                .credential_head_matches(account)
                .await
                .map_err(|_| LaunchError::AccountChanged)?;
        }
        let (selection, revision) = projection.context.as_ref().map_err(Clone::clone)?;
        selection
            .validate(&self.accounts)
            .map_err(|_| LaunchError::AccountChanged)?;
        self.settings
            .validate_revision(*revision)
            .map_err(|_| LaunchError::SettingsChanged)?;
        if let Some(started) = context_started {
            tracing::debug!(
                stage = "readiness_context", credentials = verified.len(),
                elapsed_us = %started.elapsed().as_micros(),
                "Readiness credentials, account selection and settings revalidated."
            );
        }
        Ok(())
    }

    pub(crate) fn validate_projection_target(
        &self,
        projection: &PreflightProjection,
        instance: &crate::instances::model::Instance,
    ) -> Result<(), LaunchError> {
        let target = self
            .instances
            .exclusions()
            .observe_target(instance.id.as_str())
            .map_err(|_| LaunchError::InstanceBusy)?;
        let admitted = self
            .instances
            .admit_read(&instance.id)
            .map_err(instance_error)?;
        let pin = admitted.game_directory().pin();
        if projection.scan.as_ref().is_some_and(|scan| {
            scan.as_ref()
                .is_ok_and(|scan| !scan.generation_matches(pin))
        }) {
            return Err(LaunchError::LibraryUnavailable);
        }
        self.validate_library(pin)?;
        let mut captured = instance.clone();
        captured.java_selection = None;
        if admitted.record().instance != captured {
            return Err(LaunchError::InstanceChanged);
        }
        if !target.current() {
            return Err(LaunchError::InstanceBusy);
        }
        Ok(())
    }

    pub(super) fn validate_preflight_target(
        &self,
        admitted: &ReadInstance,
    ) -> Result<Arc<crate::tasks::TargetObservation>, LaunchError> {
        let target = self
            .instances
            .exclusions()
            .observe_target(admitted.record().instance.id.as_str())
            .map_err(|_| LaunchError::InstanceBusy)?;
        let current = admitted.validate_current().map_err(instance_error)?;
        if current.instance.settings != admitted.record().instance.settings {
            return Err(LaunchError::InstanceChanged);
        }
        self.validate_library(admitted.game_directory().pin())?;
        Ok(target)
    }

    fn validate_library(&self, captured: &GenerationPin) -> Result<(), LaunchError> {
        let current = self
            .instances
            .library()
            .admit()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        if current.generation() != captured.generation()
            || current.library_id() != captured.library_id()
        {
            return Err(LaunchError::LibraryUnavailable);
        }
        Ok(())
    }

    pub(super) async fn revalidate_scan(
        &self,
        scan: Arc<crate::catalog::InstalledSnapshot>,
    ) -> Result<(), LaunchError> {
        let started = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
        let pin = self
            .instances
            .library()
            .admit()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        let checked = scan.clone();
        tokio::task::spawn_blocking(move || checked.revalidate_for(&pin))
            .await
            .map_err(|_| LaunchError::PreparationFailed)?
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        let current = self
            .instances
            .library()
            .admit()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        if !scan.generation_matches(&current) {
            return Err(LaunchError::LibraryUnavailable);
        }
        if let Some(started) = started {
            tracing::debug!(
                stage = "readiness_scan", entries = scan.entry_count(),
                elapsed_us = %started.elapsed().as_micros(),
                "Installed-version scan revalidated."
            );
        }
        Ok(())
    }

    pub(super) async fn check_preflight(
        &self,
        id: &InstanceId,
        projection: &mut PreflightProjection,
    ) -> Result<LaunchPreflight, LaunchError> {
        projection
            .budget
            .lock()
            .unwrap()
            .reserve_checks(1)
            .map_err(install_read_error)?;
        let admitted = Arc::new(self.instances.admit_read(id).map_err(instance_error)?);
        let pin = admitted.game_directory().pin().clone();
        if projection.scan.as_ref().is_some_and(|scan| {
            scan.as_ref()
                .is_ok_and(|scan| !scan.generation_matches(&pin))
        }) {
            return Err(LaunchError::LibraryUnavailable);
        }
        if projection.current.as_ref().is_some_and(|proof| {
            proof.inventory.pin.generation() != pin.generation()
                || proof.inventory.pin.library_id() != pin.library_id()
                || proof.version.id != admitted.record().instance.version_id
        }) {
            projection.current = None;
        }
        // The current row owns even a newly created proof if its waiter disappears
        // or its task panics. Only a normally joined task returns it to the list.
        let proof_slot = Arc::new(Mutex::new(projection.current.take()));
        let artifacts = self
            .instances
            .exclusions()
            .try_acquire_read_artifacts(
                std::iter::empty::<String>(),
                [crate::install::queue::library_artifact(
                    &pin.library_id().to_string(),
                )],
            )
            .map_err(|_| LaunchError::InstanceBusy)?;
        let inventories = projection.inventories.as_ref().unwrap().clone();
        let damage_lease = artifacts.clone();
        let retained = (
            admitted.clone(),
            artifacts.clone(),
            proof_slot.clone(),
            inventories.clone(),
        );
        let owned_proof = proof_slot.clone();
        let scan_slot = Arc::new(Mutex::new(projection.scan.clone()));
        let owned_scan = scan_slot.clone();
        let coordinator = self.clone();
        let host = projection.host.clone();
        let diagnostics = projection.diagnostics;
        let inspection = projection.inspection;
        let finalize_scan = projection.finalize_scan;
        let budget = projection.budget.clone();
        let runtimes = projection.runtimes.clone();
        let credentials = projection.credentials.clone();
        let task = self
            .tasks
            .try_observe(retained, move |cancel| async move {
                let mut bundle_guard = None;
                let mut observed_damage = None;
                let mut runtime_absence = None;
                let mut runtime_replaced = false;
                let mut refused_reasons = None;
                let mut captured_context = None;
                let mut disk_mb = None;
                let sample_disk = async {
                    if !diagnostics {
                        return None;
                    }
                    let game = admitted.game_directory();
                    crate::launch::resources::sample_disk([
                        game.pin().read_projection().ok()?,
                        game.read_projection().ok()?,
                    ]).await
                };
                let mut result = async {
                    // Installation can be repaired without selecting an account.
                    // Only the guarded install proof establishes that need;
                    // catalogue display flags and transient admission failures do not.
                    let previous = owned_proof.lock().unwrap().clone();
                    // A proof shared from an earlier row rechecks its version
                    // bundle (publication lane and generation) per row. Its
                    // file evidence is revalidated once, with every retained
                    // inventory, before the projection publishes.
                    let proof = if let Some(proof) = previous {
                        disk_mb = sample_disk.await;
                        if let Err(error) = proof.inventory.bundle.revalidate() {
                            *owned_proof.lock().unwrap() = None;
                            return Err(bundle_read_error(error));
                        }
                        proof
                    } else {
                        let operation = pin
                            .managed_library()
                            .map_err(|_| LaunchError::LibraryUnavailable)?;
                        bundle_guard = Some(match axial_minecraft::VersionBundleReadGuard::acquire(&operation) {
                            Ok(guard) => guard,
                            Err(error) => {
                                if diagnostics {
                                    disk_mb = sample_disk.await;
                                    let (id, message) = if error.kind() == std::io::ErrorKind::WouldBlock {
                                        (PreflightReadinessReasonId::IncompleteInstall,
                                            "Installation is changing. Wait for it to finish before launching.")
                                    } else {
                                        (PreflightReadinessReasonId::InstalledVersionsDegraded,
                                            "Installed versions could not be inspected safely.")
                                    };
                                    refused_reasons = Some(vec![PreflightReadinessReason {
                                        id,
                                        severity: PreflightReadinessSeverity::Blocking,
                                        message,
                                    }]);
                                }
                                return Ok(LaunchPreflight::refused(
                                    admitted.record().instance.id.clone(),
                                    bundle_read_error(error),
                                ));
                            }
                        });
                        if owned_scan.lock().unwrap().is_none() {
                            #[cfg(test)]
                            coordinator.installed_scans.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let scan = crate::catalog::installed_snapshot(&pin).await
                                .map(Arc::new).map_err(|_| LaunchError::LibraryUnavailable);
                            *owned_scan.lock().unwrap() = Some(scan);
                        }
                        let scan = owned_scan.lock().unwrap().clone()
                            .ok_or(LaunchError::PreparationFailed)??;
                        // Summary inputs, including this scan, are revalidated
                        // by the projection before it publishes any rows.
                        if inspection != Inspection::Summary {
                            budget.lock().unwrap().reserve_checks(scan.entry_count())
                                .map_err(install_read_error)?;
                            coordinator.revalidate_scan(scan.clone()).await?;
                        }
                        #[cfg(test)]
                        coordinator
                            .fresh_install_checks
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let collect_damage = diagnostics || scan.is_degraded() || inspection == Inspection::Summary;
                        let (installed, disk) = tokio::join!(
                            coordinator.installs.inspect_version(
                                &pin, &admitted.record().instance.version_id,
                                inspection, collect_damage, Some(budget.clone()),
                            ),
                            sample_disk,
                        );
                        disk_mb = disk;
                        let (version, evidence) = match installed {
                            Ok(VersionInspection::Ready(installed)) => {
                                let (mut installed, _) = installed
                                    .prepare_game_libraries(Some(budget.clone()))
                                    .await.map_err(game_libraries_error)?;
                                let evidence = installed.retain_inventory().map_err(install_read_error)?;
                                (installed.into_version(), evidence)
                            }
                            Ok(VersionInspection::Summary(mut summary)) => {
                                let evidence = InventoryEvidence::retain(&mut summary.evidence).map_err(install_read_error)?;
                                (Arc::new(summary.version), evidence)
                            }
                            Ok(VersionInspection::Damaged(damage)) => {
                                observed_damage = Some(damage);
                                return Ok(LaunchPreflight::refused(
                                    admitted.record().instance.id.clone(),
                                    LaunchError::InstallUnavailable,
                                ));
                            }
                            Err(error) => return Err(install_read_error(error)),
                        };
                        let inventory = Arc::new(PreflightInventory {
                            pin,
                            _lease: artifacts,
                            bundle: bundle_guard.take().unwrap(),
                            evidence,
                        });
                        let proof = Arc::new(PreflightArtifacts {
                            inventory,
                            version,
                        });
                        *owned_proof.lock().unwrap() = Some(proof.clone());
                        proof
                    };
                    let version = &proof.version;
                    let (selection, settings, _) =
                        coordinator.capture(&admitted.record().instance, None)?;
                    captured_context = Some((selection.clone(), settings.global_config_revision));
                    let result = async {
                        if let Some(account) = selection.account()
                            && account.kind() == AccountKind::Microsoft
                        {
                            if !account.owns_minecraft_java() {
                                return Err(LaunchError::OnlineAccountUnavailable);
                            }
                            let verified = credentials.lock().unwrap().iter().any(|checked| {
                                checked.account_id() == account.account_id()
                                    && checked.credential_revision() == account.credential_revision()
                            });
                            if !verified {
                                coordinator
                                    .auth
                                    .credentials(account)
                                    .await
                                    .map_err(|_| LaunchError::OnlineAccountUnavailable)?;
                                credentials.lock().unwrap().push(account.clone());
                            }
                        }
                        let target = &admitted.record().instance;
                        let required = crate::launch::integration::java_for(
                            &target.minecraft_version,
                            version,
                        );
                        let runtime = match coordinator
                            .runtime_discovery(&settings, &required)
                            .observe_for_preflight(&runtimes, &required, &settings.java_path, &cancel)
                            .await
                        {
                            Ok(RuntimeObservation::Ready(runtime)) => Some(runtime),
                            Ok(RuntimeObservation::Missing(absence)) => {
                                runtime_absence = Some(absence);
                                None
                            }
                            Ok(RuntimeObservation::Outdated(_)) => {
                                runtime_replaced = true;
                                None
                            }
                            Err(error @ (JavaDiscoveryError::Missing | JavaDiscoveryError::NotExecutable))
                                if diagnostics && settings.java_override_origin.is_some() =>
                            {
                                proof.inventory.bundle.revalidate().map_err(bundle_read_error)?;
                                let mut refused = LaunchPreflight::refused(
                                    target.id.clone(),
                                    LaunchError::RuntimeFailure(error),
                                );
                                refused.diagnostics = coordinator
                                    .preflight_diagnostics(
                                        &admitted,
                                        &settings,
                                        &host,
                                        disk_mb,
                                        PreflightReadiness {
                                            launchable: false,
                                            reasons: vec![PreflightReadinessReason {
                                                id: PreflightReadinessReasonId::JavaOverrideMissing,
                                                severity: PreflightReadinessSeverity::Blocking,
                                                message: "Selected Java override is unavailable. Choose another Java runtime.",
                                            }],
                                        },
                                    )
                                    .ok();
                                return Ok(refused);
                            }
                            Err(error) => return Err(runtime_error(error)),
                        };
                        let heap = crate::launch::resources::decide_heap(
                            settings.heap,
                            host.capacity_mb,
                            axial_resource::process_physical_work().activity().reserved_mib,
                        );
                        let (max_memory_mb, min_memory_mb, _) = settings.heap_bounds(heap.max_mb);
                        let options = launch_options(&settings, max_memory_mb, min_memory_mb)?;
                        // A runtime still to be provisioned proves its flags at launch.
                        let validated = match (
                            crate::launch::plan::validate_options(
                                &options,
                                &target.minecraft_version,
                                &version.kind,
                            ),
                            &runtime,
                        ) {
                            (Ok(()), Some(runtime)) => crate::launch::jvm::proven_launcher_args(
                                options.performance_mode,
                                &options.jvm_preset,
                                &runtime.probe,
                                runtime.managed.is_some(),
                                cancel.cancelled(),
                            )
                            .await
                            .map(|_| ()),
                            (validated, _) => validated,
                        };
                        if cancel.is_cancelled() {
                            return Err(LaunchError::Cancelled);
                        }
                        validated.map_err(|error| {
                            tracing::warn!(
                                ?error,
                                stage = "validate_options",
                                "Launch plan rejected."
                            );
                            LaunchError::PlanRejected
                        })?;
                        let diagnostics = if diagnostics {
                            Some(coordinator.preflight_diagnostics(
                                &admitted,
                                &settings,
                                &host,
                                disk_mb,
                                PreflightReadiness {
                                    launchable: true,
                                    reasons: if runtime_absence.is_some() || runtime_replaced {
                                        vec![PreflightReadinessReason {
                                            id: PreflightReadinessReasonId::ManagedRuntimeMissing,
                                            severity: PreflightReadinessSeverity::Recoverable,
                                            message: "Managed Java runtime is missing and will be prepared before launch.",
                                        }]
                                    } else {
                                        Vec::new()
                                    },
                                },
                            )?)
                        } else {
                            None
                        };
                        Ok::<_, LaunchError>(LaunchPreflight {
                            instance_id: target.id.clone(),
                            launchable: true,
                            quick_play: crate::launch::quick_play::supported(version),
                            error: None,
                            diagnostics,
                        })
                    }
                    .await;
                    selection
                        .validate(&coordinator.accounts)
                        .map_err(|_| LaunchError::AccountChanged)?;
                    coordinator
                        .settings
                        .validate_revision(settings.global_config_revision)
                        .map_err(|_| LaunchError::SettingsChanged)?;
                    result
                }
                .await;
                let observed_damage = match observed_damage {
                    Some(damage) => {
                        let reserved = budget
                            .lock()
                            .unwrap()
                            .reserve_checks(damage.entry_count())
                            .map_err(install_read_error);
                        let checked = match reserved {
                            Ok(()) => try_readiness_proof(
                                coordinator.installs.physical_work().clone(),
                                "readiness_damage",
                                move |workers| {
                                    damage.revalidate(workers).map_err(install_read_error)?;
                                    Ok(damage)
                                },
                            )
                            .await,
                            Err(error) => Err(error),
                        };
                        match checked {
                            Ok(damage) => Some(damage),
                            Err(error) => {
                                result = Err(error);
                                None
                            }
                        }
                    }
                    None => None,
                };
                let scan = owned_scan.lock().unwrap().clone();
                if finalize_scan && let Some(scan) = scan {
                    let scan = scan?;
                    let reserved = budget.lock().unwrap().reserve_checks(scan.entry_count())
                        .map_err(install_read_error);
                    match reserved {
                        Ok(()) => coordinator.revalidate_scan(scan).await?,
                        Err(error) => result = Err(error),
                    }
                }
                if finalize_scan && let Err(error) = runtimes.revalidate().await {
                    result = Err(runtime_error(error));
                }
                let final_proof = owned_proof.lock().unwrap().clone();
                if finalize_scan && let Some(proof) = &final_proof {
                    let reserved = budget.lock().unwrap()
                        .reserve_checks(proof.inventory.evidence.entry_count())
                        .map_err(install_read_error);
                    let checked = match reserved {
                        Ok(()) => {
                            let proof = proof.inventory.clone();
                            try_readiness_proof(
                                coordinator.installs.physical_work().clone(),
                                "readiness_inventory",
                                move |workers| {
                                    proof.bundle.revalidate().map_err(bundle_read_error)?;
                                    proof.evidence.revalidate(workers).map_err(install_read_error)
                                },
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = checked {
                        *owned_proof.lock().unwrap() = None;
                        result = Err(error);
                    }
                }
                if let Some((selection, revision)) = captured_context {
                    selection.validate(&coordinator.accounts)
                        .map_err(|_| LaunchError::AccountChanged)?;
                    coordinator.settings.validate_revision(revision)
                        .map_err(|_| LaunchError::SettingsChanged)?;
                }
                let observation = coordinator.validate_preflight_target(&admitted)?;
                if let Some(absence) = runtime_absence {
                    absence.revalidate()
                        .map_err(|_| LaunchError::RuntimeFailure(JavaDiscoveryError::Replaced))?;
                    let proof = final_proof.as_ref().ok_or(LaunchError::PreparationFailed)?;
                    proof.inventory.bundle.revalidate().map_err(bundle_read_error)?;
                }
                if let Some(damage) = observed_damage {
                    bundle_guard
                        .as_ref()
                        .unwrap()
                        .revalidate()
                        .map_err(bundle_read_error)?;
                    refused_reasons = Some(damage.reasons().iter().map(|&error| {
                        let (id, message) = match error {
                            InstallError::ClientJarMissing => (
                                PreflightReadinessReasonId::ClientJarMissing,
                                "Client game files are missing. Install this version before launching.",
                            ),
                            InstallError::ClientJarCorrupt => (
                                PreflightReadinessReasonId::ClientJarCorrupt,
                                "Client game files are corrupt. Repair this version before launching.",
                            ),
                            InstallError::VersionJsonMissing => (
                                PreflightReadinessReasonId::VersionJsonMissing,
                                "Installed version metadata is missing. Install this version before launching.",
                            ),
                            InstallError::LibrariesMissing => (
                                PreflightReadinessReasonId::LibrariesMissing,
                                "Required libraries are missing. Install this version before launching.",
                            ),
                            InstallError::LibrariesCorrupt => (
                                PreflightReadinessReasonId::LibrariesCorrupt,
                                "Required libraries are corrupt. Repair this version before launching.",
                            ),
                            InstallError::AssetIndexMissing => (
                                PreflightReadinessReasonId::AssetIndexMissing,
                                "Asset index is missing. Install this version before launching.",
                            ),
                            InstallError::AssetIndexCorrupt => (
                                PreflightReadinessReasonId::AssetIndexCorrupt,
                                "Asset index is corrupt. Repair this version before launching.",
                            ),
                            _ => return Err(install_read_error(error)),
                        };
                        Ok(PreflightReadinessReason {
                            id,
                            severity: PreflightReadinessSeverity::Blocking,
                            message,
                        })
                    }).collect::<Result<Vec<_>, _>>()?);
                    let evidence = damage.retain_inventory().map_err(install_read_error)?;
                    inventories.lock().unwrap().push(Arc::new(PreflightInventory {
                        pin: admitted.game_directory().pin().clone(),
                        _lease: damage_lease,
                        bundle: bundle_guard.take().unwrap(),
                        evidence,
                    }));
                }
                if diagnostics && let Some(reasons) = refused_reasons {
                    let target = &admitted.record().instance;
                    if let Ok(ref mut refused) = result
                        && let Ok((selection, settings, _)) = coordinator.capture(target, None)
                        && let Ok(facts) = coordinator.preflight_diagnostics(
                            &admitted,
                            &settings,
                            &host,
                            disk_mb,
                            PreflightReadiness { launchable: false, reasons },
                        )
                    {
                        selection.validate(&coordinator.accounts)
                            .map_err(|_| LaunchError::AccountChanged)?;
                        coordinator.settings.validate_revision(settings.global_config_revision)
                            .map_err(|_| LaunchError::SettingsChanged)?;
                        refused.diagnostics = Some(facts);
                    }
                }
                let target_version = &admitted.record().instance.version_id;
                if owned_scan.lock().unwrap().as_ref().is_some_and(|scan|
                    scan.as_ref().is_ok_and(|scan| !scan.admits_target(target_version)))
                    && let Ok(ref mut preflight) = result
                    && (preflight.launchable || preflight.diagnostics.is_some()
                        || preflight.error.as_ref().is_some_and(|error|
                            error.code == LaunchError::InstallUnavailable))
                {
                    preflight.launchable = false;
                    preflight.error = Some(LaunchError::InstalledVersionsDegraded.into());
                    if let Some(facts) = &mut preflight.diagnostics {
                        facts.readiness.launchable = false;
                        facts.readiness.reasons.push(PreflightReadinessReason {
                            id: PreflightReadinessReasonId::InstalledVersionsDegraded,
                            severity: PreflightReadinessSeverity::Blocking,
                            message: "Could not verify installed versions. Check the library folder and try again.",
                        });
                    }
                }
                drop(bundle_guard);
                if !observation.current() {
                    return Err(LaunchError::InstanceBusy);
                }
                result
            })
            .map_err(|cause| {
                tracing::debug!(stage = "readiness_task", ?cause, "Launch readiness admission refused.");
                LaunchError::AtCapacity
            })?;
        let result = task.join().await;
        projection.scan = scan_slot.lock().unwrap().clone();
        if result.is_ok() {
            projection.current = proof_slot.lock().unwrap().take();
            let mut inventories = projection.inventories.as_ref().unwrap().lock().unwrap();
            if let Some(proof) = &projection.current
                && !inventories
                    .iter()
                    .any(|inventory| Arc::ptr_eq(inventory, &proof.inventory))
            {
                inventories.push(proof.inventory.clone());
            }
        }
        result.map_err(|_| LaunchError::PreparationFailed)?
    }

    pub(super) fn preflight_diagnostics(
        &self,
        admitted: &ReadInstance,
        settings: &EffectiveLaunchSettings,
        host: &crate::launch::resources::HostResources,
        disk_mb: Option<u64>,
        readiness: PreflightReadiness,
    ) -> Result<PreflightDiagnostics, LaunchError> {
        let game = admitted.game_directory();
        game.pin()
            .read_projection()
            .map_err(|_| LaunchError::LibraryUnavailable)?;
        game.read_projection()
            .map_err(|_| LaunchError::InstanceChanged)?;
        let heap = crate::launch::resources::decide_heap(
            settings.heap,
            host.capacity_mb,
            axial_resource::process_physical_work()
                .activity()
                .reserved_mib,
        );
        let budget = crate::launch::resources::capture_with_disk(
            host,
            self.sessions.resource_use(),
            self.installs.active_count(),
            heap.max_mb,
            disk_mb,
        );
        Ok(PreflightDiagnostics::from_capture(
            settings, heap, budget, readiness,
        ))
    }
}
