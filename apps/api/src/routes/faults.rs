//! What Axial does in the background, and the games that failed.

use super::error::{ApiError, PublicError};
use axial_app::{
    faults::finder::{FaultError, Finder},
    instances::model::InstanceId,
    resources::{ResourceError, ResourceService},
};
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    routing::{delete, get, post},
};
use futures_util::{Stream, stream};
use std::{convert::Infallible, sync::Arc};

#[derive(Clone)]
struct Faults {
    finder: Finder,
    resources: Arc<ResourceService>,
}

pub fn router(finder: Finder, resources: Arc<ResourceService>) -> Router {
    Router::new()
        .route("/api/v1/activity/events", get(events))
        .route("/api/v1/instances/{id}/fault", delete(dismiss))
        .route(
            "/api/v1/instances/{id}/fault/search",
            post(search).delete(stop),
        )
        .route(
            "/api/v1/instances/{id}/fault/fresh-settings",
            post(fresh_settings),
        )
        .route("/api/v1/instances/{id}/fault/trust", post(trust))
        .with_state(Faults { finder, resources })
}

impl PublicError for FaultError {
    fn status(&self) -> StatusCode {
        match self {
            Self::NothingToFind => StatusCode::NOT_FOUND,
            Self::Closing => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

/// What changed is told by the stream, which would otherwise race with the reply.
type Reply = Result<StatusCode, ApiError>;

fn id(raw: &str) -> Result<InstanceId, FaultError> {
    raw.parse().map_err(|_| FaultError::NothingToFind)
}

async fn dismiss(State(state): State<Faults>, Path(raw): Path<String>) -> Reply {
    state.finder.dismiss(&id(&raw)?);
    Ok(StatusCode::NO_CONTENT)
}

async fn search(State(state): State<Faults>, Path(raw): Path<String>) -> Reply {
    state.finder.search(&id(&raw)?)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stop(State(state): State<Faults>, Path(raw): Path<String>) -> Reply {
    state.finder.stop(&id(&raw)?);
    Ok(StatusCode::NO_CONTENT)
}

async fn trust(State(state): State<Faults>, Path(raw): Path<String>) -> Reply {
    let id = id(&raw)?;
    let trusted = tokio::task::spawn_blocking(move || state.finder.trust(&id)).await;
    trusted.map_err(|_| FaultError::Closing)??;
    Ok(StatusCode::NO_CONTENT)
}

/// Puts the settings aside that the search found to be at fault.
async fn fresh_settings(State(state): State<Faults>, Path(raw): Path<String>) -> Reply {
    let id = id(&raw)?;
    let files = state.finder.stale_settings(&id)?;
    let moved = state.resources.set_aside(&id, files)?.join().await;
    moved.map_err(|_| ResourceError::Busy)??;
    state.finder.dismiss(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn events(State(state): State<Faults>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let changes = state.finder.changes();
    let first = (state.finder, changes, true);
    let events = stream::unfold(first, |(finder, mut changes, is_first)| async move {
        if !is_first {
            changes.changed().await.ok()?;
        }
        changes.borrow_and_update();
        let event = Event::default().json_data(finder.activity()).ok()?;
        Some((Ok(event), (finder, changes, false)))
    });
    Sse::new(events).keep_alive(KeepAlive::default())
}
