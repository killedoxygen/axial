//! The settings workflow. Telemetry consent changes only after a durable commit.

use super::{
    ConfigPatch, ConfigView, FlagOverridePatch, FlagsResponse, SettingsError, SettingsStore,
};
use crate::{
    tasks::{CancellationToken, TaskOwner},
    telemetry::{Telemetry, TelemetryErrorKind, TelemetryEvent},
};
use serde_json::Value;
use std::{future::Future, sync::Arc};

#[derive(Clone)]
pub struct SettingsService {
    store: Arc<SettingsStore>,
    telemetry: Arc<Telemetry>,
    tasks: TaskOwner,
}

impl SettingsService {
    pub fn new(
        store: Arc<SettingsStore>,
        telemetry: Arc<Telemetry>,
        tasks: TaskOwner,
    ) -> Result<Self, SettingsError> {
        if store.telemetry_identity_enabled() != telemetry.export_configured() {
            return Err(SettingsError::Unavailable);
        }
        Ok(Self {
            store,
            telemetry,
            tasks,
        })
    }

    pub async fn config(&self) -> Result<ConfigView, SettingsError> {
        self.clone().blocking(|owner| owner.store.current()).await
    }

    pub async fn commit(&self, patch: ConfigPatch) -> Result<ConfigView, SettingsError> {
        self.owned(move |owner, cancellation| async move {
            let consent = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(SettingsError::Unavailable),
                consent = owner.telemetry.consent_change_owned() => consent,
            };
            if cancellation.is_cancelled() {
                return Err(SettingsError::Unavailable);
            }
            owner
                .blocking(move |owner| {
                    // An opt-out that fails must not export its own failure.
                    let report = patch.telemetry_enabled != Some(false);
                    let commit = owner.store.commit(patch).inspect_err(|error| {
                        if report {
                            owner.report_save_failure(error);
                        }
                    })?;
                    let began = consent.publish(
                        commit.config.telemetry_enabled,
                        commit.telemetry_identity.as_deref(),
                    );
                    // The start of Axial went by before the player agreed.
                    if began {
                        owner.telemetry.emit(TelemetryEvent::AppStarted);
                    }
                    Ok(commit.config)
                })
                .await
        })
        .await
    }

    pub async fn flags(&self) -> Result<FlagsResponse, SettingsError> {
        self.clone()
            .blocking(|owner| owner.store.list_flags())
            .await
    }

    pub async fn update_flag(
        &self,
        key: String,
        patch: FlagOverridePatch,
    ) -> Result<FlagsResponse, SettingsError> {
        self.owned_blocking(move |owner| {
            owner
                .store
                .update_flag(&key, patch)
                .inspect_err(|error| owner.report_save_failure(error))
        })
        .await
    }

    pub async fn interface_preferences(&self) -> Result<Option<Value>, SettingsError> {
        self.clone()
            .blocking(|owner| owner.store.interface_preferences())
            .await
    }

    pub async fn save_interface_preferences(&self, value: Value) -> Result<(), SettingsError> {
        self.owned_blocking(move |owner| owner.store.save_interface_preferences(&value))
            .await
    }

    /// The accepted task owns the write through persistence and publication,
    /// even when the requester stops waiting or shutdown begins.
    async fn owned<T, F, Fut>(&self, work: F) -> Result<T, SettingsError>
    where
        T: Send + 'static,
        F: FnOnce(Self, CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, SettingsError>> + Send + 'static,
    {
        let owner = self.clone();
        self.tasks
            .try_spawn((), move |cancellation| work(owner, cancellation))
            .map_err(|_| SettingsError::Unavailable)?
            .join()
            .await
            .map_err(|_| SettingsError::Unavailable)?
    }

    async fn owned_blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, SettingsError> + Send + 'static,
    ) -> Result<T, SettingsError> {
        self.owned(move |owner, cancellation| async move {
            if cancellation.is_cancelled() {
                return Err(SettingsError::Unavailable);
            }
            owner.blocking(work).await
        })
        .await
    }

    async fn blocking<T: Send + 'static>(
        self,
        work: impl FnOnce(&Self) -> Result<T, SettingsError> + Send + 'static,
    ) -> Result<T, SettingsError> {
        tokio::task::spawn_blocking(move || work(&self))
            .await
            .map_err(|_| SettingsError::Unavailable)?
    }

    fn report_save_failure(&self, error: &SettingsError) {
        if matches!(
            error,
            SettingsError::Storage(_) | SettingsError::Unavailable
        ) {
            self.telemetry.emit(TelemetryEvent::ErrorCaptured {
                kind: TelemetryErrorKind::ConfigSaveFailed,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{MetadataStore, StorageError};
    use serde_json::json;

    struct Fixture {
        metadata: Arc<MetadataStore>,
        telemetry: Arc<Telemetry>,
        settings: SettingsService,
    }

    fn fixture(telemetry: Arc<Telemetry>) -> Fixture {
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        let store = Arc::new(
            SettingsStore::new_with_telemetry_identity(
                metadata.clone(),
                telemetry.export_configured(),
            )
            .unwrap(),
        );
        let settings = SettingsService::new(store, telemetry.clone(), TaskOwner::new(8)).unwrap();
        Fixture {
            metadata,
            telemetry,
            settings,
        }
    }

    fn unconfigured() -> Fixture {
        fixture(Arc::new(Telemetry::new(None)))
    }

    fn patch(value: serde_json::Value) -> ConfigPatch {
        serde_json::from_value(value).unwrap()
    }

    fn reject_settings_writes(metadata: &MetadataStore) {
        metadata.transaction(|transaction| -> Result<(), StorageError> {
            transaction.execute_batch("CREATE TRIGGER reject_settings BEFORE UPDATE ON settings_config BEGIN SELECT RAISE(ABORT,'private-path'); END;")?;
            Ok(())
        }).unwrap();
    }

    #[tokio::test]
    async fn a_failed_commit_keeps_the_settings_and_names_no_path() {
        let f = unconfigured();
        reject_settings_writes(&f.metadata);
        let error = f
            .settings
            .commit(patch(json!({"music_track":2})))
            .await
            .unwrap_err();
        assert!(matches!(error, SettingsError::Storage(_)));
        assert!(!error.to_string().contains("private-path"));
        assert_eq!(f.settings.store.current().unwrap().revision, 0);
    }

    #[tokio::test]
    async fn consent_publishes_only_after_commit_and_failed_opt_out_is_not_exported() {
        let f = fixture(Telemetry::configured_for_test());
        let event = TelemetryEvent::AppStarted;
        assert!(!f.telemetry.emit(event));
        f.settings
            .commit(patch(json!({"telemetry_enabled":true})))
            .await
            .unwrap();
        let first = f.settings.store.telemetry_identity().unwrap().unwrap();
        assert!(f.telemetry.emit(event));
        f.settings
            .commit(patch(json!({"telemetry_enabled":false})))
            .await
            .unwrap();
        assert!(!f.telemetry.emit(event));
        assert_eq!(f.settings.store.telemetry_identity().unwrap(), None);
        f.settings
            .commit(patch(json!({"telemetry_enabled":true})))
            .await
            .unwrap();
        assert_ne!(
            f.settings.store.telemetry_identity().unwrap().unwrap(),
            first
        );
        reject_settings_writes(&f.metadata);
        let save_failures = |telemetry: &Telemetry| {
            telemetry
                .queued_events_for_test()
                .into_iter()
                .filter(|event| {
                    matches!(
                        event,
                        TelemetryEvent::ErrorCaptured {
                            kind: TelemetryErrorKind::ConfigSaveFailed
                        }
                    )
                })
                .count()
        };
        let before = save_failures(&f.telemetry);
        assert!(
            f.settings
                .commit(patch(json!({"telemetry_enabled":false})))
                .await
                .is_err()
        );
        assert!(f.settings.store.current().unwrap().telemetry_enabled);
        assert_eq!(save_failures(&f.telemetry), before);
        assert!(
            f.settings
                .commit(patch(json!({"music_track":1})))
                .await
                .is_err()
        );
        assert_eq!(save_failures(&f.telemetry), before + 1);
        assert_eq!(f.settings.store.current().unwrap().revision, 3);
    }
}
