use super::error::{ApiError, ApiResult, Extracted, update_failure};
use axial_app::update::{UpdateInfo, UpdateService};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;

pub fn router(updates: UpdateService) -> Router {
    Router::new()
        .route("/api/v1/update", get(check))
        .route("/api/v1/update/download", post(download))
        .route("/api/v1/update/apply", post(apply))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(updates)
}

async fn check(State(updates): State<UpdateService>) -> ApiResult<UpdateInfo> {
    Ok(Json(updates.check().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadRequest {
    version: String,
}

async fn download(
    State(updates): State<UpdateService>,
    request: Result<Json<DownloadRequest>, JsonRejection>,
) -> ApiResult<()> {
    let request = request.or_refuse(invalid_request)?;
    Ok(Json(updates.download(&request.version).await?))
}

async fn apply(State(updates): State<UpdateService>) -> ApiResult<()> {
    Ok(Json(updates.apply().await?))
}

fn invalid_request() -> ApiError {
    update_failure(
        StatusCode::BAD_REQUEST,
        "invalid_update_request",
        "Provide an update version in a valid download request.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axial_app::update::{NativeUpdateAdapter, UpdateError, UpdateFuture, UpdatePhase};
    use axum::{body::Body, http::Request, response::IntoResponse};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use tower::ServiceExt;

    struct FixtureAdapter {
        complete_apply: bool,
    }

    impl NativeUpdateAdapter for FixtureAdapter {
        fn check(&self, service: UpdateService) -> UpdateFuture<UpdateInfo> {
            Box::pin(async move {
                let attempt = service.begin_check()?;
                service.checked(
                    attempt,
                    Some(("1.1.0", "https://example.com/releases/1.1.0")),
                );
                Ok(service.snapshot().info.unwrap())
            })
        }

        fn download(&self, service: UpdateService, version: String) -> UpdateFuture<()> {
            Box::pin(async move {
                let attempt = service.begin_download(&version)?;
                service.progress(attempt, 100, Some(100));
                service.verifying(attempt);
                service.staged(attempt);
                Ok(())
            })
        }

        fn apply(&self, service: UpdateService) -> UpdateFuture<()> {
            let complete = self.complete_apply;
            Box::pin(async move {
                let attempt = service.begin_apply()?;
                if complete {
                    service.installed(attempt);
                }
                Ok(())
            })
        }
    }

    fn fixture(complete_apply: bool) -> UpdateService {
        let updates = UpdateService::new("1.0.0");
        updates
            .attach_adapter(Arc::new(FixtureAdapter { complete_apply }))
            .unwrap();
        updates
    }

    async fn request(
        updates: &UpdateService,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let response = router(updates.clone())
            .oneshot(
                request
                    .body(Body::from(body.unwrap_or("").to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn commands_reach_the_adapter_and_change_the_state() {
        for complete_apply in [false, true] {
            let updates = fixture(complete_apply);
            let (status, info) = request(&updates, "GET", "/api/v1/update", None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(info["latest_version"], "1.1.0");
            assert_eq!(info["available"], true);
            let (status, accepted) = request(
                &updates,
                "POST",
                "/api/v1/update/download",
                Some(r#"{"version":"1.1.0"}"#),
            )
            .await;
            assert_eq!((status, accepted), (StatusCode::OK, Value::Null));
            let ready = updates.snapshot().flow;
            assert_eq!(ready.phase, UpdatePhase::Ready);
            assert!(ready.can_apply);
            let (status, accepted) = request(&updates, "POST", "/api/v1/update/apply", None).await;
            assert_eq!((status, accepted), (StatusCode::OK, Value::Null));
            assert_eq!(
                updates.snapshot().flow.phase,
                if complete_apply {
                    UpdatePhase::RestartPending
                } else {
                    UpdatePhase::Applying
                }
            );
        }
    }

    #[tokio::test]
    async fn version_and_operation_fences_are_reported_without_advancing_state() {
        let updates = fixture(false);
        let before = updates.snapshot();
        let (status, error) = request(&updates, "POST", "/api/v1/update/apply", None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["code"], "update_not_ready");
        assert_eq!(updates.snapshot(), before);

        request(&updates, "GET", "/api/v1/update", None).await;
        let checked = updates.snapshot();
        let (status, error) = request(
            &updates,
            "POST",
            "/api/v1/update/download",
            Some(r#"{"version":"9.9.9"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["code"], "update_stale_release");
        assert_eq!(updates.snapshot(), checked);

        request(
            &updates,
            "POST",
            "/api/v1/update/download",
            Some(r#"{"version":"1.1.0"}"#),
        )
        .await;
        let ready = updates.snapshot();
        assert_eq!(ready.flow.phase, UpdatePhase::Ready);
        let (status, error) = request(&updates, "GET", "/api/v1/update", None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["code"], "update_busy");
        assert_eq!(updates.snapshot(), ready);
    }

    #[tokio::test]
    async fn download_requires_a_strict_version_body() {
        let updates = fixture(false);
        request(&updates, "GET", "/api/v1/update", None).await;
        let before = updates.snapshot();
        for body in [
            None,
            Some("{"),
            Some(r#"{"version":"1.1.0","path":"/tmp/package"}"#),
        ] {
            let (status, error) = request(&updates, "POST", "/api/v1/update/download", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body:?}");
            assert_eq!(error["code"], "invalid_update_request");
            assert_eq!(updates.snapshot(), before);
        }
    }

    #[tokio::test]
    async fn a_failed_update_says_why() {
        let response = ApiError::from(UpdateError::Failed("No answer.")).into_response();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            json!({ "code": "update_failed", "error": "No answer." })
        );
    }

    #[tokio::test]
    async fn unsupported_check_download_and_apply_never_publish_success() {
        let updates = UpdateService::new("1.0.0");
        let before = updates.snapshot();
        for (method, path, body) in [
            ("GET", "/api/v1/update", None),
            (
                "POST",
                "/api/v1/update/download",
                Some(r#"{"version":"1.1.0"}"#),
            ),
            ("POST", "/api/v1/update/apply", None),
        ] {
            let (status, error) = request(&updates, method, path, body).await;
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
            assert_eq!(error["code"], "update_unsupported");
            assert!(
                error["error"]
                    .as_str()
                    .unwrap()
                    .contains("trusted release feed")
            );
            assert_eq!(updates.snapshot(), before);
        }
    }
}
