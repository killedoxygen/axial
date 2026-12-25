pub mod accounts;
pub mod content;
pub(crate) mod error;
pub mod events;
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

use axial_app::public::ApplicationStatus;
use axum::{
    Json, Router,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};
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

pub(crate) fn status_router(warnings: Vec<String>) -> Router {
    Router::new()
        .route("/api/v1/status", get(status))
        .with_state(warnings.into())
}

async fn status(State(warnings): State<Arc<[String]>>) -> Json<ApplicationStatus> {
    Json(ApplicationStatus {
        version: env!("CARGO_PKG_VERSION"),
        dev_mode: cfg!(debug_assertions),
        warnings: warnings.to_vec(),
    })
}
