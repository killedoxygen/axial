use super::{
    error::{ApiError, ApiResult, Extracted},
    media,
};
use axial_app::import::{
    ImportError, ImportLauncher, ImportService, ImportState, StartImportRequest,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    response::Response,
    routing::{get, post},
};

/// A folder the player chooses comes from the native shell, never from here.
pub fn router(import: ImportService) -> Router {
    Router::new()
        .route("/api/v1/import", get(state))
        .route("/api/v1/import/launchers", get(launchers))
        .route("/api/v1/import/{id}/picture", get(picture))
        .route("/api/v1/import/look", post(look))
        .route("/api/v1/import/start", post(start))
        .route("/api/v1/import/stop", post(stop))
        .with_state(import)
        .layer(DefaultBodyLimit::max(64 << 10))
}

async fn state(State(import): State<ImportService>) -> Json<ImportState> {
    Json(import.snapshot())
}

async fn launchers(State(import): State<ImportService>) -> ApiResult<Vec<ImportLauncher>> {
    let launchers = tokio::task::spawn_blocking(move || import.launchers()).await;
    Ok(Json(launchers.map_err(|_| ImportError::Closed)??))
}

async fn picture(
    State(import): State<ImportService>,
    Path(id): Path<u32>,
) -> Result<Response, ApiError> {
    let picture = tokio::task::spawn_blocking(move || import.picture(id)).await;
    let (content_type, bytes) = picture.map_err(|_| ImportError::Closed)??;
    Ok(media(content_type, "no-store", bytes))
}

async fn look(State(import): State<ImportService>) -> ApiResult<ImportState> {
    Ok(Json(import.look(None)?))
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
