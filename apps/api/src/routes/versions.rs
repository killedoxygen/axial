use super::error::ApiResult;
use axial_app::catalog::{CatalogService, VersionsResponse};
use axum::{Json, Router, extract::State, routing::get};

pub fn router(catalog: CatalogService) -> Router {
    Router::new()
        .route("/api/v1/versions", get(installed))
        .with_state(catalog)
}

async fn installed(State(catalog): State<CatalogService>) -> ApiResult<VersionsResponse> {
    Ok(Json(catalog.installed().await?))
}
