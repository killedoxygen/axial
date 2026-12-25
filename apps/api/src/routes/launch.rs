//! HTTP adapts domain-owned sessions; reconnects never repeat a launch mutation.

use super::error::{ApiResult, Extracted};
use axial_app::launch::{
    coordinator::{LaunchCoordinator, LaunchError, LaunchIntentView, LaunchRequest},
    reports::{LaunchProofRecord, LaunchReportStore, valid_report_id},
    session::{SessionLogsResponse, SessionManager, SessionSnapshot},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    routing::{get, post},
};

#[derive(Clone)]
struct LaunchState {
    coordinator: LaunchCoordinator,
    sessions: SessionManager,
}

pub fn router(coordinator: LaunchCoordinator, sessions: SessionManager) -> Router {
    Router::new()
        .route("/api/v1/launch", post(launch))
        .route("/api/v1/launch/prepare/{id}", post(prepare))
        .route("/api/v1/launch/{id}/destinations", get(destinations))
        .route("/api/v1/launch/intents/{key}", get(intent))
        .route("/api/v1/launch/{id}/kill", post(kill))
        .route("/api/v1/launch/{id}/logs", get(logs))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(LaunchState {
            coordinator,
            sessions,
        })
}

async fn prepare(
    State(state): State<LaunchState>,
    Path(id): Path<String>,
) -> ApiResult<Option<u32>> {
    let id = id.parse().map_err(|_| LaunchError::InvalidRequest)?;
    Ok(Json(state.coordinator.warm(id).await))
}

#[derive(serde::Deserialize)]
struct DestinationQuery {
    version: String,
}

async fn destinations(
    State(state): State<LaunchState>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<DestinationQuery>,
) -> ApiResult<Vec<axial_app::launch::QuickPlay>> {
    let id = id.parse().map_err(|_| LaunchError::InvalidRequest)?;
    Ok(Json(
        state.coordinator.destinations(id, query.version).await,
    ))
}

async fn launch(
    State(state): State<LaunchState>,
    request: Result<Json<LaunchRequest>, JsonRejection>,
) -> ApiResult<SessionSnapshot> {
    let request = request.or_refuse(|| LaunchError::InvalidRequest)?;
    Ok(Json(state.coordinator.launch(request).await?))
}

async fn intent(
    State(state): State<LaunchState>,
    Path(key): Path<String>,
) -> ApiResult<LaunchIntentView> {
    Ok(Json(
        state
            .coordinator
            .intent(&key)?
            .ok_or(LaunchError::InstanceNotFound)?,
    ))
}

fn session_id(id: &str) -> Result<(), LaunchError> {
    uuid::Uuid::parse_str(id)
        .ok()
        .filter(|uuid| !uuid.is_nil() && uuid.to_string() == id)
        .map(|_| ())
        .ok_or(LaunchError::InvalidRequest)
}

async fn kill(State(state): State<LaunchState>, Path(id): Path<String>) -> ApiResult<()> {
    session_id(&id)?;
    let stopped = state.sessions.stop_by_session_id(&id);
    stopped.map_err(|_| LaunchError::InstanceNotFound)?;
    Ok(Json(()))
}

async fn logs(
    State(state): State<LaunchState>,
    Path(id): Path<String>,
) -> ApiResult<SessionLogsResponse> {
    session_id(&id)?;
    let entries = state
        .sessions
        .logs_by_session_id(&id)
        .ok_or(LaunchError::InstanceNotFound)?;
    Ok(Json(SessionLogsResponse { entries }))
}

pub fn reports_router(reports: LaunchReportStore) -> Router {
    Router::new()
        .route("/api/v1/launch/reports", get(reports_list))
        .route("/api/v1/launch/reports/{id}", get(report))
        .with_state(reports)
}

async fn reports_list(State(reports): State<LaunchReportStore>) -> ApiResult<serde_json::Value> {
    let reports = reports
        .list_recent(64)
        .map_err(|_| LaunchError::PreparationFailed)?;
    Ok(Json(serde_json::json!({ "reports": reports })))
}

async fn report(
    State(reports): State<LaunchReportStore>,
    Path(id): Path<String>,
) -> ApiResult<LaunchProofRecord> {
    if !valid_report_id(&id) {
        return Err(LaunchError::InvalidRequest.into());
    }
    let report = reports
        .get(&id)
        .map_err(|_| LaunchError::PreparationFailed)?
        .ok_or(LaunchError::InstanceNotFound)?;
    Ok(Json(report))
}
