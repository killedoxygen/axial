//! The one stream that tells the interface what is true.

use axial_app::live::Live;
use axum::{
    Router,
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
    routing::get,
};
use futures_util::{Stream, StreamExt};
use tokio::sync::watch;

pub fn router(live: Live, closing: watch::Receiver<bool>) -> Router {
    Router::new()
        .route("/api/v1/events", get(events))
        .with_state((live, closing))
}

async fn events(
    State((live, mut closing)): State<(Live, watch::Receiver<bool>)>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    // An open connection would hold up the end of the application.
    let closed = async move { drop(closing.wait_for(|closing| *closing).await) };
    let events = live
        .changes()
        .map(|change| Event::default().json_data(change))
        .take_until(closed);
    Sse::new(events).keep_alive(KeepAlive::default())
}
