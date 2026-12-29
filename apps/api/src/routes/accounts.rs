use super::error::{ApiError, ApiResult, Extracted, account_failure};
use axial_app::accounts::{
    model::AccountId, session::AuthError, session::AuthService, view::AccountListResponse,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, patch, post},
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Clone)]
struct Accounts {
    auth: Arc<AuthService>,
    sign_in_available: bool,
}

impl Accounts {
    /// Every command answers with the accounts as it left them.
    async fn after(&self, done: Result<(), AuthError>) -> ApiResult<AccountListResponse> {
        done?;
        Ok(Json(self.auth.account_list(self.sign_in_available).await?))
    }
}

/// Mount inside the authenticated local API boundary. The native composition sets
/// `sign_in_available` only after its sign-in window commands are registered.
pub fn router(auth: Arc<AuthService>, sign_in_available: bool) -> Router {
    Router::new()
        .route("/api/v1/accounts", get(list))
        .route("/api/v1/accounts/offline", post(add_offline))
        .route(
            "/api/v1/accounts/{account_id}",
            patch(rename_offline).delete(remove),
        )
        .route("/api/v1/accounts/{account_id}/select", post(select))
        .route("/api/v1/accounts/{account_id}/refresh", post(refresh))
        .route("/api/v1/accounts/{account_id}/sync", post(sync))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(Accounts {
            auth,
            sign_in_available,
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OfflinePlayer {
    username: String,
}

type Player = Result<Json<OfflinePlayer>, JsonRejection>;

fn invalid_request() -> ApiError {
    account_failure(
        StatusCode::BAD_REQUEST,
        "Invalid account request.".into(),
        "account_input_invalid",
    )
}

async fn list(State(state): State<Accounts>) -> ApiResult<AccountListResponse> {
    state.after(Ok(())).await
}

async fn add_offline(
    State(state): State<Accounts>,
    player: Player,
) -> ApiResult<AccountListResponse> {
    let name = player.or_refuse(invalid_request)?.username;
    let added = state
        .auth
        .change(move |accounts| accounts.add_offline(&name));
    state.after(added.await).await
}

async fn rename_offline(
    State(state): State<Accounts>,
    Path(id): Path<String>,
    player: Player,
) -> ApiResult<AccountListResponse> {
    let id = AccountId::parse(&id)?;
    let name = player.or_refuse(invalid_request)?.username;
    let renamed = state
        .auth
        .change(move |accounts| accounts.rename_offline(&id, &name));
    state.after(renamed.await).await
}

async fn select(
    State(state): State<Accounts>,
    Path(id): Path<String>,
) -> ApiResult<AccountListResponse> {
    let id = AccountId::parse(&id)?;
    let selected = state.auth.change(move |accounts| accounts.select(&id));
    state.after(selected.await).await
}

async fn remove(
    State(state): State<Accounts>,
    Path(id): Path<String>,
) -> ApiResult<AccountListResponse> {
    let removed = state.auth.remove(AccountId::parse(&id)?);
    state.after(removed.await).await
}

async fn refresh(
    State(state): State<Accounts>,
    Path(id): Path<String>,
) -> ApiResult<AccountListResponse> {
    let refreshed = state.auth.ready_sign_in(&AccountId::parse(&id)?).await;
    state.after(refreshed.map(drop)).await
}

async fn sync(
    State(state): State<Accounts>,
    Path(id): Path<String>,
) -> ApiResult<AccountListResponse> {
    let synced = state.auth.sync_profile(AccountId::parse(&id)?);
    state.after(synced.await).await
}

#[cfg(test)]
mod tests {
    use crate::fixture::Profile;
    use reqwest::{Method, StatusCode};
    use serde_json::json;

    #[tokio::test]
    async fn offline_players_are_added_renamed_chosen_and_removed() {
        let profile = Profile::start().await;
        let api = &profile.api;
        let list = api.get("/api/v1/accounts").await;
        assert_eq!(list, json!({"sign_in_available":false,"accounts":[]}));
        api.post("/api/v1/accounts/offline", json!({"username":"Alex"}))
            .await;
        let added = api
            .post("/api/v1/accounts/offline", json!({"username":"Steve"}))
            .await;
        assert_eq!(added["accounts"][1]["display_name"], "Steve");
        assert_eq!(added["accounts"][1]["active"], true);
        let steve = added["accounts"][1]["account_id"].as_str().unwrap();
        let steve = format!("/api/v1/accounts/{steve}");
        let renamed = api
            .request(Method::PATCH, &steve, Some(json!({"username":"Notch"})))
            .await;
        let notch = &renamed["accounts"][1];
        assert_eq!(
            notch["account_id"],
            "offline-b50ad385829d3141a2167e7d7539ba7f"
        );
        assert_eq!(notch["active"], true);
        assert_eq!(
            api.response(Method::POST, &format!("{steve}/select"), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let alex = renamed["accounts"][0]["account_id"].as_str().unwrap();
        let alex = format!("/api/v1/accounts/{alex}");
        let chosen = api
            .request(Method::POST, &format!("{alex}/select"), None)
            .await;
        assert_eq!(chosen["accounts"][0]["active"], true);
        assert_eq!(chosen["accounts"][1]["active"], false);
        let (status, error) = api
            .response(Method::POST, &format!("{alex}/refresh"), None)
            .await;
        assert_eq!(status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(error["status"], "sign_in_required");
        let left = api.request(Method::DELETE, &alex, None).await;
        assert_eq!(left["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(left["accounts"][0]["display_name"], "Notch");
        assert_eq!(left["accounts"][0]["active"], false);
        assert_eq!(
            api.response(
                Method::POST,
                "/api/v1/accounts/offline",
                Some(json!({"name":"x"}))
            )
            .await,
            (
                StatusCode::BAD_REQUEST,
                json!({"error":"Invalid account request.","status":"account_input_invalid"})
            )
        );
        profile.close().await;
    }
}
