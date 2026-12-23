use super::error::{ApiResult, Extracted};
use axial_app::import::{ImportError, ImportService, ImportState, StartImportRequest};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    routing::{get, post},
};

/// A folder the player chooses comes from the native shell, never from here.
pub fn router(import: ImportService) -> Router {
    Router::new()
        .route("/api/v1/import", get(state))
        .route("/api/v1/import/look", post(look))
        .route("/api/v1/import/start", post(start))
        .route("/api/v1/import/stop", post(stop))
        .with_state(import)
        .layer(DefaultBodyLimit::max(64 << 10))
}

async fn state(State(import): State<ImportService>) -> Json<ImportState> {
    Json(import.snapshot())
}

async fn look(State(import): State<ImportService>) -> ApiResult<ImportState> {
    Ok(Json(import.look()?))
}

async fn start(
    State(import): State<ImportService>,
    request: Result<Json<StartImportRequest>, JsonRejection>,
) -> ApiResult<ImportState> {
    let request = request.or_refuse(|| ImportError::Nothing)?;
    Ok(Json(import.start(request)?))
}

async fn stop(State(import): State<ImportService>) -> Json<ImportState> {
    Json(import.stop())
}
