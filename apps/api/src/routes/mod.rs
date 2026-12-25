pub mod accounts;
pub mod content;
pub(crate) mod error;
pub mod faults;
pub mod import;
pub mod install;
pub mod instances;
pub mod java;
pub mod launch;
pub mod music;
pub mod resources;
pub mod settings;
pub mod skin;
pub mod system;
pub mod telemetry;
pub mod update;
pub mod versions;

use axial_app::{
    library::{AdmissionState, LibraryLifecycle, LibraryMode},
    public::ApplicationStatus,
    settings::SettingsStore,
};
use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use error::{ApiError, ApiResult};
use std::sync::Arc;

/// Media bodies are never sniffed; `cache` states their reuse policy.
pub(crate) fn media(content_type: &'static str, cache: &'static str, bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, cache),
        ],
        bytes,
    )
        .into_response()
}

pub(crate) fn status_router(
    settings: Arc<SettingsStore>,
    library: LibraryLifecycle,
    warnings: Vec<String>,
) -> Router {
    Router::new()
        .route("/api/v1/status", get(status))
        .with_state((settings, library, warnings.into()))
}

async fn status(
    State((settings, library, warnings)): State<(
        Arc<SettingsStore>,
        LibraryLifecycle,
        Arc<[String]>,
    )>,
) -> ApiResult<ApplicationStatus> {
    let unavailable = || {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Application status is unavailable.",
        )
    };
    let config = tokio::task::spawn_blocking(move || settings.current())
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    let snapshot = library.snapshot();
    let mut warnings = warnings.to_vec();
    if snapshot.admission == AdmissionState::Unavailable {
        warnings.push("The selected external library is unavailable. Its files have been preserved; restore its location and restart the launcher.".into());
    }
    Ok(Json(ApplicationStatus {
        version: env!("CARGO_PKG_VERSION"),
        dev_mode: cfg!(debug_assertions),
        setup_required: !config.onboarding_done
            && snapshot.admission == AdmissionState::Open
            && snapshot
                .current
                .is_some_and(|generation| generation.mode == LibraryMode::Managed),
        warnings,
    }))
}
