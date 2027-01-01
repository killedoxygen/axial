use super::{
    content::MAX_CHANGE_BYTES,
    error::{ApiResult, Extracted},
};
use axial_app::{
    install::{
        model::{InstallAccepted, InstallQueueRequest},
        queue::{InstallError, InstallQueue},
    },
    instances::setup::SetupService,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    routing::{delete, post},
};
use std::sync::Arc;

pub fn router(queue: Arc<InstallQueue>, setup: Arc<SetupService>) -> Router {
    Router::new()
        .route("/api/v1/install/prepare", post(prepare))
        .route("/api/v1/install/queue", post(enqueue))
        .route("/api/v1/install/queue/{id}", delete(remove))
        .route(
            "/api/v1/install/queue/failures/{operation_id}",
            delete(dismiss_failure),
        )
        .with_state(queue.clone())
        .merge(
            Router::new()
                .route("/api/v1/install/queue/retry", post(retry))
                // A retry also spells out what the first request could leave out.
                .layer(DefaultBodyLimit::max(2 * MAX_CHANGE_BYTES))
                .with_state((queue, setup)),
        )
        .layer(DefaultBodyLimit::max(64 << 10))
}

async fn prepare(
    State(queue): State<Arc<InstallQueue>>,
    version: Result<Json<String>, JsonRejection>,
) -> ApiResult<()> {
    let version = version.or_refuse(|| InstallError::InvalidRequest)?;
    queue.prepare_downloads(version).await?;
    Ok(Json(()))
}

async fn enqueue(
    State(queue): State<Arc<InstallQueue>>,
    request: Result<Json<InstallQueueRequest>, JsonRejection>,
) -> ApiResult<InstallAccepted> {
    let request = request.or_refuse(|| InstallError::InvalidRequest)?;
    Ok(Json(queue.enqueue(request).await?))
}
async fn retry(
    State((queue, setup)): State<(Arc<InstallQueue>, Arc<SetupService>)>,
    request: Result<Json<InstallQueueRequest>, JsonRejection>,
) -> ApiResult<InstallAccepted> {
    let request = request.or_refuse(|| InstallError::InvalidRequest)?;
    if setup.retry_queued_setup(&request).await? {
        return Ok(Json(InstallAccepted::default()));
    }
    Ok(Json(queue.retry(request).await?))
}
async fn remove(
    State(queue): State<Arc<InstallQueue>>,
    Path(id): Path<String>,
) -> ApiResult<InstallAccepted> {
    Ok(Json(queue.remove(&id).await?))
}
async fn dismiss_failure(
    State(queue): State<Arc<InstallQueue>>,
    Path(operation_id): Path<String>,
) -> ApiResult<InstallAccepted> {
    let operation_id = axial_app::public::OperationId::parse(&operation_id)
        .map_err(|_| InstallError::InvalidRequest)?;
    queue.dismiss_failure(&operation_id);
    Ok(Json(InstallAccepted::default()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TestInputs, fixture::Profile};
    use axial_app::{
        instances::model::{Instance, InstanceError, InstanceId},
        settings::InstanceSettings,
        storage::rusqlite::params,
    };
    use axum::http::StatusCode;
    use reqwest::Method;
    use serde_json::json;
    use std::time::Duration;
    use tokio::{net::TcpListener, sync::Semaphore};

    #[tokio::test]
    async fn composed_retry_route_prioritizes_an_ordinary_intent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requested = Arc::new(Semaphore::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let provider = tokio::spawn({
            let requested = requested.clone();
            let gate = gate.clone();
            async move {
                axum::serve(
                    listener,
                    Router::new().fallback(move || {
                        let requested = requested.clone();
                        let gate = gate.clone();
                        async move {
                            requested.add_permits(1);
                            gate.acquire().await.unwrap().forget();
                            StatusCode::BAD_GATEWAY
                        }
                    }),
                )
                .await
                .unwrap();
            }
        });
        let endpoints =
            axial_minecraft::download::InstallTestEndpoints::from_loopback_base_url(&base);
        let profile = Profile::start_with(TestInputs {
            endpoints: Some(endpoints),
            ..TestInputs::default()
        })
        .await;
        let services = &profile.services;
        let post = |path, body| profile.api.response(Method::POST, path, Some(body));
        let (status, response) = post(
            "/api/v1/install/queue",
            json!({ "kind":"vanilla", "version_id":"blocked" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        tokio::time::timeout(Duration::from_secs(5), requested.acquire())
            .await
            .expect("accepted installer reaches loopback provider")
            .unwrap()
            .forget();
        let (status, response) = post(
            "/api/v1/install/queue",
            json!({ "kind":"vanilla", "version_id":"pending" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let (status, response) = post(
            "/api/v1/install/queue/retry",
            json!({ "kind":"vanilla", "version_id":"retry" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let waiting = services.installs.snapshot().items;
        let versions: Vec<_> = waiting
            .iter()
            .map(|item| item.install_item.version_id.as_str())
            .collect();
        assert_eq!(versions, ["retry", "pending"]);
        for item in &waiting {
            services.installs.remove(&item.queue_id).await.unwrap();
        }
        gate.add_permits(32);
        profile.close().await;
        provider.abort();
    }

    #[tokio::test]
    async fn composed_retry_route_rejects_a_changed_pending_setup_before_queue_admission() {
        let profile = Profile::start().await;
        let services = &profile.services;
        let id = InstanceId::new();
        let registry = services.instances.registry();
        let stored = json!({
            "kind":"content", "artifacts":[], "install":{"kind":"vanilla", "version_id":"1.21.4"}
        });
        registry.storage().transaction(|tx| {
            registry.insert(tx, Instance {
                id: id.clone(), name:"Pending fixture".into(), version_id:"1.21.4".into(),
                created_at:"2026-01-01T00:00:00Z".into(), last_played_at:String::new(),
                art_seed:0, tone:None, settings:InstanceSettings::default(), java_selection:None, icon:String::new(),
                loader_key:"vanilla".into(), minecraft_version:"1.21.4".into(), revision:1,
            })?;
            // This fixture has no folder. A retry with other choices must fail
            // before one is needed.
            tx.execute("INSERT INTO instance_setups(instance_id,request_json,is_stopped) VALUES(?1,?2,0)", params![
                id.as_str(), stored.to_string(),
            ])?;
            Ok::<_, InstanceError>(())
        }).unwrap();
        let before = services.installs.snapshot();
        let (status, response) = profile
            .api
            .response(
                Method::POST,
                "/api/v1/install/queue/retry",
                Some(json!({
                    "kind":"content", "instance_id":id, "label":"Setting up Pending fixture",
                    "action":{"kind":"install", "selections":[{
                        "canonical_id":"modrinth:changed", "kind":"resource_pack", "version_id":"v2"
                    }], "allow_incompatible":false}
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{response}");
        assert_eq!(
            response,
            json!({"error":InstanceError::Conflict.to_string()})
        );
        assert_eq!(services.installs.snapshot(), before);
        assert!(
            !services
                .profile_root
                .join("instances")
                .join(id.as_str())
                .exists()
        );
        profile.close().await;
    }
}
