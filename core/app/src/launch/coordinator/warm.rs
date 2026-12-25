use super::*;

impl LaunchCoordinator {
    pub async fn destinations(
        &self,
        id: InstanceId,
        version: String,
    ) -> Vec<crate::launch::QuickPlay> {
        let instances = self.instances.clone();
        let sessions = self.sessions.clone();
        let Ok(task) = self.tasks.try_observe((), move |_| async move {
            tokio::task::spawn_blocking(move || {
                let admitted = instances.admit_read(&id).ok()?;
                let record = admitted.record();
                if record.instance.version_id != version {
                    return None;
                }
                let mut targets = sessions.recent_targets(&id, &version).ok()?;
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
        self.anticipate(id.clone());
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
            let Some(installed) = coordinator
                .installs
                .warm_version(pin, &instance.version_id)
                .await
            else {
                return;
            };
            let required = installed.version().java_for(&instance.minecraft_version);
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
            let natives = if let Ok(root) = root {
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
                                crate::install::vanilla::NativeUse::Warm,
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
}
