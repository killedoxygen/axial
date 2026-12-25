use super::error::{ApiResult, Extracted};
use axial_app::{
    install::{
        model::{InstallAccepted, InstallQueueRequest},
        queue::{InstallError, InstallQueue},
    },
    instances::setup::SetupService,
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    routing::{delete, post},
};
use std::sync::Arc;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryQuery {
    expected_install_id: Option<String>,
}

/// Mount beneath the composition owner's capability and stream-ticket checks.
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
    Ok(Json(queue.enqueue(request).await?.into()))
}
async fn retry(
    State((queue, setup)): State<(Arc<InstallQueue>, Arc<SetupService>)>,
    query: Result<Query<RetryQuery>, QueryRejection>,
    request: Result<Json<InstallQueueRequest>, JsonRejection>,
) -> ApiResult<InstallAccepted> {
    let query = query.or_refuse(|| InstallError::InvalidRequest)?;
    let request = request.or_refuse(|| InstallError::InvalidRequest)?;
    if let Some(id) = query.expected_install_id {
        if !uuid::Uuid::parse_str(&id).is_ok_and(|parsed| parsed.to_string() == id) {
            return Err(InstallError::InvalidRequest.into());
        }
        return Ok(Json(queue.retry_retained(&id, &request).await?.into()));
    }
    if setup.retry_queued_setup(&request).await? {
        return Ok(Json(InstallAccepted::default()));
    }
    Ok(Json(queue.retry(request).await?.into()))
}
async fn remove(
    State(queue): State<Arc<InstallQueue>>,
    Path(id): Path<String>,
) -> ApiResult<InstallAccepted> {
    Ok(Json(queue.remove(&id).await?.into()))
}
async fn dismiss_failure(
    State(queue): State<Arc<InstallQueue>>,
    Path(operation_id): Path<String>,
) -> ApiResult<InstallAccepted> {
    let operation_id = axial_app::public::OperationId::parse(&operation_id)
        .map_err(|_| InstallError::InvalidRequest)?;
    Ok(Json(queue.dismiss_failure(&operation_id).into()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use axial_app::{
        instances::model::{Instance, InstanceError, InstanceId},
        settings::InstanceSettings,
        storage::rusqlite::params,
    };
    use axum::http::StatusCode;
    use serde_json::{Value, json};
    use std::time::Duration;
    use tokio::{net::TcpListener, sync::Semaphore};

    async fn post(
        services: &crate::DesktopServices,
        path: &str,
        request: Value,
    ) -> (StatusCode, Value) {
        crate::fixture::Api::new(services)
            .response(reqwest::Method::POST, path, Some(request))
            .await
    }

    #[tokio::test]
    async fn composed_retry_route_prioritizes_an_ordinary_intent() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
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
        let services = crate::start_profile_with_test_endpoints(
            root.path().join("profile"),
            axial_minecraft::download::InstallTestEndpoints::from_loopback_base_url(&base).unwrap(),
        )
        .await
        .unwrap();
        let (status, response) = post(
            &services,
            "/api/v1/install/queue",
            json!({
                "kind":"vanilla", "version_id":"blocked"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        tokio::time::timeout(Duration::from_secs(5), requested.acquire())
            .await
            .expect("accepted installer reaches loopback provider")
            .unwrap()
            .forget();
        let (status, response) = post(
            &services,
            "/api/v1/install/queue",
            json!({
                "kind":"vanilla", "version_id":"pending"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let (status, response) = post(
            &services,
            "/api/v1/install/queue/retry",
            json!({
                "kind":"vanilla", "version_id":"retry"
            }),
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
        services.server.shutdown().await.unwrap();
        provider.abort();
    }

    #[tokio::test]
    async fn composed_retry_route_rejects_a_changed_pending_setup_before_queue_admission() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let services = crate::start_in_profile(root.path().join("profile"), None)
            .await
            .unwrap();
        let id = InstanceId::new();
        let library_id = services.library.admit().unwrap().library_id().to_string();
        let registry = services.instances.registry();
        let stored = json!({
            "kind":"content", "selection_id":"vanilla|1.21.4", "version_id":"1.21.4",
            "target":{"loader":"vanilla", "game_version":"1.21.4", "supports_mods":false},
            "selections":[{"canonical_id":"modrinth:accepted", "kind":"resource_pack", "version_id":"v1"}],
            "artifacts":[], "install":{"kind":"vanilla", "version_id":"1.21.4"},
            "fingerprint":"fixture", "expires_at_ms":0, "create":null
        });
        registry.storage().transaction(|tx| {
            let reserved = registry.reserve(tx, Instance {
                id: id.clone(), name:"Pending fixture".into(), version_id:"1.21.4".into(),
                created_at:"2026-01-01T00:00:00Z".into(), last_played_at:String::new(),
                art_seed:0, settings:InstanceSettings::default(), java_selection:None, icon:String::new(),
                loader_key:"vanilla".into(), minecraft_version:"1.21.4".into(), revision:1,
            }, &library_id)?;
            // This rejection fixture intentionally has no filesystem authority.
            // Changed retry intent must fail before directory admission.
            registry.commit_reserved(tx, &reserved)?;
            tx.execute("INSERT INTO instance_setups(instance_id,plan_id,request_json,phase) VALUES(?1,?2,?3,'pending')", params![
                id.as_str(), uuid::Uuid::new_v4().to_string(), stored.to_string(),
            ])?;
            Ok::<_, InstanceError>(())
        }).unwrap();
        let before = services.installs.snapshot();
        let (status, response) = post(
            &services,
            "/api/v1/install/queue/retry",
            json!({
                "kind":"content", "instance_id":id, "label":"Setting up Pending fixture",
                "action":{"kind":"install", "selections":[{
                    "canonical_id":"modrinth:changed", "kind":"resource_pack", "version_id":"v2"
                }], "allow_incompatible":false}
            }),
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
        services.server.shutdown().await.unwrap();
    }
}
