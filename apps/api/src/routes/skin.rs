//! HTTP adaptation only. Mount under the authenticated local transport boundary.

use super::{
    error::{ApiError, ApiResult, Extracted},
    media,
};
use axial_app::public::StatusResponse;
use axial_app::{
    accounts::model::AccountId,
    media::SKIN_PNG_MAX_BYTES,
    skins::{
        ProfileMedia,
        library::{
            CapeUpdate, ReplaceSkinOptions, SaveSkinOptions, SavedSkinDeleteResult,
            SavedSkinRecord, SkinNormalizeResponse, UpdateSavedSkinRequest, normalize_upload,
            validate_variant,
        },
        lookup::{ProfileMediaError, UsernameProfile},
        view::{ProfileResetResponse, SkinApplyResponse, SkinCancelResponse, SkinFlushResponse},
    },
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query, State, rejection::QueryRejection},
    http::StatusCode,
    response::Response,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, de::DeserializeOwned};
use std::sync::Arc;

type Media = Result<Response, ApiError>;
type SkinState = Arc<ProfileMedia>;

pub fn router(service: SkinState) -> Router {
    Router::new()
        .route("/api/v1/skin/profile/reset", post(reset_skin))
        .route("/api/v1/skin/profile/file", get(profile_file))
        .route("/api/v1/skin/cape/file", get(cape_file))
        .route("/api/v1/skin/cape/reset", post(reset_cape))
        .route("/api/v1/skin/lookup", get(lookup))
        .route("/api/v1/skin/lookup/file", get(lookup_file))
        .route("/api/v1/skin/lookup/cape", get(lookup_cape))
        .route("/api/v1/skins/normalize", post(normalize))
        .route("/api/v1/skins", post(save))
        .route("/api/v1/skins/from-profile", post(save_profile))
        .route("/api/v1/skins/from-username", post(save_username))
        .route("/api/v1/skins/pending", delete(cancel))
        .route("/api/v1/skins/{texture_key}", delete(remove).put(update))
        .route("/api/v1/skins/{texture_key}/texture", put(replace))
        .route("/api/v1/skins/{texture_key}/file", get(saved_file))
        .route("/api/v1/skins/{texture_key}/apply", post(apply))
        .route("/api/v1/skins/flush", post(flush))
        .with_state(service)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LookupQuery {
    username: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileFileQuery {
    texture: Option<String>,
    profile: Option<String>,
    skin: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapeQuery {
    id: String,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveQuery {
    name: Option<String>,
    variant: Option<String>,
    cape_id: Option<String>,
    source: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceQuery {
    name: Option<String>,
    variant: Option<String>,
    cape_id: Option<String>,
    clear_cape: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyQuery {
    defer: Option<bool>,
    account_id: AccountId,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountQuery {
    account_id: AccountId,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingCommandQuery {
    account_id: AccountId,
    expected_generation: u64,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FromProfile {
    name: Option<String>,
    variant: Option<String>,
    mark_current: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FromUsername {
    username: String,
    name: Option<String>,
    variant: Option<String>,
}

fn invalid_request() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "Invalid skin request.")
}

fn query<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    query.or_refuse(invalid_request)
}

async fn json_body<T: DeserializeOwned>(body: Body) -> Result<T, ApiError> {
    let bytes = to_bytes(body, 4096).await.map_err(|_| invalid_request())?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_request())
}

async fn image_body(body: Body) -> Result<axum::body::Bytes, ApiError> {
    to_bytes(body, SKIN_PNG_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "Skin upload is too large."))
}

fn variant(value: Option<&str>) -> Result<Option<axial_app::media::SkinVariant>, ApiError> {
    Ok(value.map(validate_variant).transpose()?)
}

fn image(bytes: Vec<u8>, immutable: bool) -> Response {
    let cache = if immutable {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-store"
    };
    media("image/png", cache, bytes)
}

async fn profile_file(
    State(service): State<SkinState>,
    parameters: Result<Query<ProfileFileQuery>, QueryRejection>,
) -> Media {
    let parameters = query(parameters)?;
    let png = service
        .profile_file_for_identity(
            parameters.texture.as_deref(),
            parameters.profile.as_deref(),
            parameters.skin.as_deref(),
        )
        .await?;
    Ok(image(png, parameters.texture.is_some()))
}

async fn cape_file(
    State(service): State<SkinState>,
    parameters: Result<Query<CapeQuery>, QueryRejection>,
) -> Media {
    Ok(image(
        service.cape_file(&query(parameters)?.id).await?,
        false,
    ))
}

async fn lookup(
    State(service): State<SkinState>,
    parameters: Result<Query<LookupQuery>, QueryRejection>,
) -> ApiResult<UsernameProfile> {
    let profile = service
        .delivery
        .lookup
        .lookup(&query(parameters)?.username)
        .await?;
    Ok(Json(profile))
}

async fn lookup_file(
    State(service): State<SkinState>,
    parameters: Result<Query<LookupQuery>, QueryRejection>,
) -> Media {
    let profile = service
        .delivery
        .lookup
        .lookup(&query(parameters)?.username)
        .await?;
    Ok(image(
        service.delivery.skin(&profile.texture_url).await?,
        false,
    ))
}

async fn lookup_cape(
    State(service): State<SkinState>,
    parameters: Result<Query<LookupQuery>, QueryRejection>,
) -> Media {
    let profile = service
        .delivery
        .lookup
        .lookup(&query(parameters)?.username)
        .await?;
    let url = profile.cape_url.ok_or(ProfileMediaError::MissingCape)?;
    Ok(image(service.delivery.cape(&url).await?, false))
}

async fn normalize(body: Body) -> ApiResult<SkinNormalizeResponse> {
    Ok(Json(normalize_upload(&image_body(body).await?)?))
}

async fn save(
    State(service): State<SkinState>,
    parameters: Result<Query<SaveQuery>, QueryRejection>,
    body: Body,
) -> ApiResult<SavedSkinRecord> {
    let parameters = query(parameters)?;
    let variant = variant(parameters.variant.as_deref())?;
    let record = service
        .save_upload(
            &image_body(body).await?,
            SaveSkinOptions {
                name: parameters.name.unwrap_or_default(),
                variant,
                cape_id: parameters.cape_id,
            },
            parameters.source.as_deref(),
        )
        .await?;
    Ok(Json(record))
}

async fn save_profile(
    State(service): State<SkinState>,
    parameters: Result<Query<AccountQuery>, QueryRejection>,
    body: Body,
) -> ApiResult<SavedSkinRecord> {
    let parameters = query(parameters)?;
    let request: FromProfile = json_body(body).await?;
    let record = service
        .save_profile(
            request.name,
            variant(request.variant.as_deref())?,
            request.mark_current.unwrap_or(false),
            &parameters.account_id,
        )
        .await?;
    Ok(Json(record))
}

async fn save_username(State(service): State<SkinState>, body: Body) -> ApiResult<SavedSkinRecord> {
    let request: FromUsername = json_body(body).await?;
    let record = service
        .save_username(
            &request.username,
            request.name,
            variant(request.variant.as_deref())?,
        )
        .await?;
    Ok(Json(record))
}

async fn remove(
    State(service): State<SkinState>,
    Path(key): Path<String>,
) -> ApiResult<StatusResponse> {
    match service.delete_saved(&key).await? {
        SavedSkinDeleteResult::Deleted(_) => Ok(Json(StatusResponse::new("deleted"))),
        SavedSkinDeleteResult::Missing => Err(ProfileMediaError::SavedSkinMissing.into()),
        SavedSkinDeleteResult::Applied => Err(ApiError::new(
            StatusCode::CONFLICT,
            "Reset or apply another skin before deleting the applied saved skin.",
        )),
    }
}

async fn update(
    State(service): State<SkinState>,
    Path(key): Path<String>,
    body: Body,
) -> ApiResult<SavedSkinRecord> {
    let request: UpdateSavedSkinRequest = json_body(body).await?;
    let record = service
        .update_saved(&key, request)
        .await?
        .ok_or(ProfileMediaError::SavedSkinMissing)?;
    Ok(Json(record))
}

async fn replace(
    State(service): State<SkinState>,
    Path(key): Path<String>,
    parameters: Result<Query<ReplaceQuery>, QueryRejection>,
    body: Body,
) -> ApiResult<SavedSkinRecord> {
    let parameters = query(parameters)?;
    let cape_id = match (parameters.clear_cape, parameters.cape_id) {
        (Some(true), Some(_)) => return Err(invalid_request()),
        (Some(true), None) => CapeUpdate::Clear,
        (_, cape_id) => cape_id.map(CapeUpdate::Set).unwrap_or_default(),
    };
    let variant = variant(parameters.variant.as_deref())?;
    let record = service
        .replace_saved(
            &key,
            &image_body(body).await?,
            ReplaceSkinOptions {
                name: parameters.name,
                variant,
                cape_id,
            },
        )
        .await?
        .ok_or(ProfileMediaError::SavedSkinMissing)?;
    Ok(Json(record))
}

async fn saved_file(State(service): State<SkinState>, Path(key): Path<String>) -> Media {
    let png = service
        .library
        .read_png(&key)?
        .ok_or(ProfileMediaError::SavedSkinMissing)?;
    Ok(image(png, true))
}

async fn apply(
    State(service): State<SkinState>,
    Path(key): Path<String>,
    parameters: Result<Query<ApplyQuery>, QueryRejection>,
) -> ApiResult<SkinApplyResponse> {
    let parameters = query(parameters)?;
    let accepted = service.queue(&key, &parameters.account_id)?;
    if parameters.defer.unwrap_or(false) {
        return Ok(Json(SkinApplyResponse::queued(key, accepted)));
    }
    service
        .flush_generation(&accepted.account_id, accepted.generation)
        .await?;
    Ok(Json(SkinApplyResponse::applied(key)))
}

async fn flush(
    State(service): State<SkinState>,
    parameters: Result<Query<PendingCommandQuery>, QueryRejection>,
) -> ApiResult<SkinFlushResponse> {
    let parameters = query(parameters)?;
    let account = parameters.account_id.as_str();
    service
        .flush_generation(account, parameters.expected_generation)
        .await?;
    Ok(Json(SkinFlushResponse::new(1)))
}

async fn cancel(
    State(service): State<SkinState>,
    parameters: Result<Query<PendingCommandQuery>, QueryRejection>,
) -> ApiResult<SkinCancelResponse> {
    let parameters = query(parameters)?;
    let cleared = service.cancel(&parameters.account_id, parameters.expected_generation)?;
    Ok(Json(SkinCancelResponse::new(cleared)))
}

async fn reset_skin(
    State(service): State<SkinState>,
    parameters: Result<Query<AccountQuery>, QueryRejection>,
) -> ApiResult<ProfileResetResponse> {
    reset(service, parameters, true).await
}

async fn reset_cape(
    State(service): State<SkinState>,
    parameters: Result<Query<AccountQuery>, QueryRejection>,
) -> ApiResult<ProfileResetResponse> {
    reset(service, parameters, false).await
}

async fn reset(
    service: SkinState,
    parameters: Result<Query<AccountQuery>, QueryRejection>,
    skin: bool,
) -> ApiResult<ProfileResetResponse> {
    let parameters = query(parameters)?;
    service.reset(skin, &parameters.account_id).await?;
    Ok(Json(ProfileResetResponse::new(skin)))
}

#[cfg(test)]
mod tests {
    use crate::fixture::{Api, Profile};
    use axial_app::accounts::{microsoft::MinecraftProfile, model::AccountId};
    use reqwest::{Method, StatusCode};
    use serde_json::{Value, json};

    struct Fixture {
        profile: Profile,
        key: String,
    }

    impl Fixture {
        async fn new() -> Self {
            let profile = Profile::start().await;
            let mut png = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut png, 64, 64);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(&[11, 22, 33, 255].repeat(64 * 64))
                    .unwrap();
            }
            let (status, saved) = Api::json(
                profile
                    .api
                    .builder(Method::POST, "/api/v1/skins?name=Fixture%20skin")
                    .header("content-type", "image/png")
                    .body(png),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{saved}");
            Self {
                key: saved["texture_key"].as_str().unwrap().into(),
                profile,
            }
        }

        /// Adds the account and chooses it.
        fn add_account(&self, profile_id: &str, name: &str) -> AccountId {
            let profile = MinecraftProfile {
                id: profile_id.into(),
                name: name.into(),
                skins: Vec::new(),
                capes: Vec::new(),
            };
            let accounts = &self.profile.services.accounts;
            accounts.sign_in(&profile, b"sealed").unwrap().id
        }

        fn select(&self, account: &AccountId) {
            self.profile.services.accounts.select(account).unwrap();
        }

        /// The saved skins and the queued one, as the interface sees them.
        async fn skins(&self) -> Value {
            let mut skins = self.profile.api.state("skins").await;
            // The countdown changes between reads; the queued choice does not.
            if let Some(pending) = skins["pending"].as_object_mut() {
                pending.remove("due_in_ms");
            }
            skins
        }

        async fn pending(&self) -> Value {
            self.skins().await["pending"].take()
        }

        async fn request(&self, method: Method, path: &str) -> (StatusCode, Value) {
            self.profile.api.response(method, path, None).await
        }

        fn apply_path(&self, account: &AccountId) -> String {
            format!(
                "/api/v1/skins/{}/apply?defer=true&account_id={account}",
                self.key,
            )
        }

        async fn queue(&self, account: &AccountId) -> u64 {
            let (status, body) = self.request(Method::POST, &self.apply_path(account)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["status"], "queued");
            assert_eq!(body["view_model"], json!({"summary":"Skin queued."}));
            assert_eq!(body["pending"]["account_id"], account.as_str());
            assert_eq!(body["pending"]["texture_key"], self.key);
            body["pending"]["generation"].as_u64().unwrap()
        }

        async fn finish(self) {
            let services = &self.profile.services;
            for account in services.accounts.list().unwrap() {
                services.skins.account_removed(account.id.as_str());
            }
            self.profile.close().await;
        }
    }

    fn pending_path(route: &str, account: &AccountId, generation: u64) -> String {
        format!("/api/v1/skins/{route}?account_id={account}&expected_generation={generation}")
    }

    #[tokio::test]
    async fn skin_commands_reach_only_the_account_they_name() {
        let fixture = Fixture::new().await;
        let first = fixture.add_account("12345678123442348234123456789abc", "PlayerOne");
        let second = fixture.add_account("22345678123442348234123456789abc", "PlayerTwo");
        let generation = fixture.queue(&second).await;
        let waiting = fixture.pending().await;
        assert_eq!(waiting["phase"], "queued");
        for route in ["/api/v1/skin/profile/reset", "/api/v1/skin/cape/reset"] {
            let (status, _) = fixture.request(Method::POST, route).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            fixture.queue(&first).await;
            // It cancels the waiting skin before the unreadable sign-in of the fixture refuses it.
            let reset = format!("{route}?account_id={first}");
            let (status, _) = fixture.request(Method::POST, &reset).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(fixture.pending().await, waiting);
            fixture.select(&first);
            assert_eq!(fixture.pending().await["phase"], "idle");
            fixture.select(&second);
        }
        let cancel = pending_path("pending", &first, generation);
        let (status, _) = fixture.request(Method::DELETE, &cancel).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(fixture.pending().await, waiting);
        fixture.finish().await;
    }

    #[tokio::test]
    async fn stale_pending_generation_cannot_cancel_or_flush_a_newer_choice() {
        let fixture = Fixture::new().await;
        let account = fixture.add_account("12345678123442348234123456789abc", "PlayerOne");
        let old_generation = fixture.queue(&account).await;
        let current_generation = fixture.queue(&account).await;
        assert!(current_generation > old_generation);
        let before = fixture.pending().await;
        for (method, route) in [(Method::DELETE, "pending"), (Method::POST, "flush")] {
            let (status, body) = fixture
                .request(method, &pending_path(route, &account, old_generation))
                .await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(fixture.pending().await, before);
        }
        let (status, body) = fixture
            .request(
                Method::DELETE,
                &pending_path("pending", &account, current_generation),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["cleared"], true);
        let after = fixture.pending().await;
        assert_eq!(after["phase"], "idle");
        assert!(after["texture_key"].is_null());
        fixture.finish().await;
    }

    #[tokio::test]
    async fn account_mutations_require_explicit_command_preconditions() {
        let fixture = Fixture::new().await;
        let account = fixture.add_account("12345678123442348234123456789abc", "PlayerOne");
        for (method, path) in [
            (
                Method::POST,
                format!("/api/v1/skins/{}/apply?defer=true", fixture.key),
            ),
            (Method::POST, "/api/v1/skins/flush".into()),
            (Method::DELETE, "/api/v1/skins/pending".into()),
            (
                Method::DELETE,
                format!("/api/v1/skins/pending?account_id={account}"),
            ),
        ] {
            assert_eq!(
                fixture.request(method, &path).await.0,
                StatusCode::BAD_REQUEST
            );
        }
        assert!(fixture.pending().await.is_null());
        fixture.finish().await;
    }
}
