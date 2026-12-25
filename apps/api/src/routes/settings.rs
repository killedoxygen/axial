//! Settings, interface preferences and feature flags.

use super::error::{ApiResult, json_rejection};
use axial_app::settings::{
    ConfigPatch, ConfigView, FlagOverridePatch, FlagsResponse, SettingsService,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    routing::{get, put},
};
use serde_json::Value;

const MAX_INTERFACE_PREFERENCES_BYTES: usize = 512 * 1024;

pub fn router(settings: SettingsService) -> Router {
    Router::new()
        .route("/api/v1/config", get(config).put(update_config))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .merge(
            Router::new()
                .route(
                    "/api/v1/config/interface-preferences",
                    get(interface_preferences).put(save_interface_preferences),
                )
                .layer(DefaultBodyLimit::max(MAX_INTERFACE_PREFERENCES_BYTES)),
        )
        .merge(
            Router::new()
                .route("/api/v1/flags", get(flags))
                .route("/api/v1/flags/{key}", put(update_flag))
                .layer(DefaultBodyLimit::max(4096)),
        )
        .with_state(settings)
}

async fn config(State(settings): State<SettingsService>) -> ApiResult<ConfigView> {
    Ok(Json(settings.config().await?))
}

async fn update_config(
    State(settings): State<SettingsService>,
    request: Result<Json<ConfigPatch>, JsonRejection>,
) -> ApiResult<ConfigView> {
    let Json(patch) = request.map_err(json_rejection)?;
    Ok(Json(settings.commit(patch).await?))
}

async fn interface_preferences(
    State(settings): State<SettingsService>,
) -> ApiResult<Option<Value>> {
    Ok(Json(settings.interface_preferences().await?))
}

async fn save_interface_preferences(
    State(settings): State<SettingsService>,
    request: Result<Json<Value>, JsonRejection>,
) -> ApiResult<()> {
    let Json(preferences) = request.map_err(json_rejection)?;
    settings.save_interface_preferences(preferences).await?;
    Ok(Json(()))
}

async fn flags(State(settings): State<SettingsService>) -> ApiResult<FlagsResponse> {
    Ok(Json(settings.flags().await?))
}

async fn update_flag(
    State(settings): State<SettingsService>,
    Path(key): Path<String>,
    request: Result<Json<FlagOverridePatch>, JsonRejection>,
) -> ApiResult<FlagsResponse> {
    let Json(patch) = request.map_err(json_rejection)?;
    Ok(Json(settings.update_flag(key, patch).await?))
}

#[cfg(test)]
mod tests {
    use crate::fixture::{Api, Profile};
    use axial_app::settings::ConfigView;
    use reqwest::{Method, StatusCode};
    use serde_json::{Value, json};

    const INTERFACE: &str = "/api/v1/config/interface-preferences";

    async fn raw(api: &Api, path: &str, body: String) -> (StatusCode, Value) {
        Api::json(
            api.builder(Method::PUT, path)
                .header("content-type", "application/json")
                .body(body),
        )
        .await
    }

    #[tokio::test]
    async fn refusals_are_fixed_bounded_json_and_change_nothing() {
        let profile = Profile::start().await;
        let api = &profile.api;
        for body in [
            json!({"username":"Steve"}),
            json!({"launch_auth_mode":"online"}),
            json!({"library_dir":"/private/secret-value"}),
        ] {
            assert_eq!(
                api.response(Method::PUT, "/api/v1/config", Some(body))
                    .await,
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({"error":"Invalid JSON request."})
                )
            );
        }
        for (path, body, status) in [
            (
                "/api/v1/config",
                json!({"max_memory_mb":32769}),
                StatusCode::BAD_REQUEST,
            ),
            (
                "/api/v1/flags/unknown",
                json!({"enabled":true}),
                StatusCode::NOT_FOUND,
            ),
        ] {
            assert_eq!(
                api.response(Method::PUT, path, Some(body)).await.0,
                status,
                "{path}"
            );
        }
        assert_eq!(
            raw(
                api,
                "/api/v1/config",
                "{\"java_path_override\":\"secret-value".into()
            )
            .await,
            (
                StatusCode::BAD_REQUEST,
                json!({"error":"Invalid JSON syntax."})
            )
        );
        for (path, limit) in [
            (INTERFACE, super::MAX_INTERFACE_PREFERENCES_BYTES),
            ("/api/v1/config", 64 * 1024),
        ] {
            assert_eq!(
                raw(api, path, format!("{}null", " ".repeat(limit))).await,
                (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error":"Request body is too large."})
                )
            );
        }
        assert_eq!(api.read(INTERFACE).await.1, json!(null));
        assert_eq!(
            profile.services.settings.current().unwrap(),
            ConfigView::default()
        );
        profile.close().await;
    }

    #[tokio::test]
    async fn interface_preferences_come_back_as_they_were_sent() {
        let profile = Profile::start().await;
        let api = &profile.api;
        for value in [
            json!({"theme":"nether","route":{"name":"settings"}}),
            json!({"theme":"birch","customHue":180.5}),
        ] {
            api.put(INTERFACE, value.clone()).await;
            assert_eq!(api.get(INTERFACE).await, value);
        }
        profile.close().await;
    }
}
