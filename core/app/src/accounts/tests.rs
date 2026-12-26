//! Selected-account profile sync against a loopback Minecraft services fixture.

use super::{
    directory::AccountDirectory,
    microsoft::MinecraftProfile,
    model::{Account, AccountId},
    session::{AuthError, AuthService},
    sign_in::Seal,
};
use crate::{storage::MetadataStore, tasks::TaskOwner};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

const PROFILE: &str = "12345678123442348234123456789abc";

type Reply = Arc<Mutex<(StatusCode, Value)>>;

#[derive(Clone)]
struct Provider {
    profile: Reply,
    entitlements: Reply,
    pause: Arc<Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>>,
}

fn profile() -> Value {
    json!({"id":PROFILE,"name":"CurrentPlayer","skins":[],"capes":[]})
}

async fn provider_profile(
    State(state): State<Provider>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    assert!(headers.get("authorization").is_some());
    let pause = state.pause.lock().unwrap().take();
    if let Some((entered, resume)) = pause {
        entered.send(()).unwrap();
        resume.await.unwrap();
    }
    let (status, body) = state.profile.lock().unwrap().clone();
    (status, Json(body))
}

async fn provider_entitlements(
    State(state): State<Provider>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    assert!(headers.get("authorization").is_some());
    let (status, body) = state.entitlements.lock().unwrap().clone();
    (status, Json(body))
}

struct Fixture {
    directory: Arc<AccountDirectory>,
    auth: AuthService,
    id: AccountId,
    provider: Provider,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn fixture() -> Fixture {
    let provider = Provider {
        profile: Arc::new(Mutex::new((StatusCode::OK, profile()))),
        entitlements: Arc::new(Mutex::new((
            StatusCode::OK,
            json!({"items":[{"name":"game_minecraft"}]}),
        ))),
        pause: Arc::default(),
    };
    let provider_app = Router::new()
        .route("/profile", get(provider_profile))
        .route("/entitlements", get(provider_entitlements))
        .with_state(provider.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, provider_app).await.unwrap() });
    let metadata = Arc::new(MetadataStore::in_memory().unwrap());
    let directory = Arc::new(AccountDirectory::new(metadata).unwrap());
    let auth = AuthService::new(directory.clone(), Seal::in_memory(), TaskOwner::new(16))
        .with_profile_endpoints_for_tests(&base);
    let old = MinecraftProfile::fixture(PROFILE, "OldPlayer");
    let id = auth.login_fixture(old).await.id;
    Fixture {
        directory,
        auth,
        id,
        provider,
        server,
    }
}

impl Fixture {
    async fn sync(&self) -> Result<(), AuthError> {
        self.auth.sync_profile(self.id.clone()).await
    }

    fn account(&self) -> Account {
        self.directory.get(&self.id).unwrap()
    }
}

#[tokio::test]
async fn sync_keeps_the_sign_in_and_reports_negative_ownership() {
    let f = fixture().await;
    let signed_in = f.auth.sign_in(&f.id).await.unwrap();
    f.sync().await.unwrap();
    assert_eq!(f.account().name, "CurrentPlayer");
    assert!(f.account().owns_minecraft_java);

    *f.provider.entitlements.lock().unwrap() = (StatusCode::OK, json!({"items":[]}));
    f.sync().await.unwrap();
    assert_eq!(f.account().name, "CurrentPlayer");
    assert!(!f.account().owns_minecraft_java);
    assert_eq!(f.auth.sign_in(&f.id).await.unwrap(), signed_in);

    *f.provider.entitlements.lock().unwrap() = (
        StatusCode::OK,
        json!({"items":[{"name":"product_minecraft"}]}),
    );
    f.sync().await.unwrap();
    let (account, sign_in) = f.auth.ready_sign_in(&f.id).await.unwrap();
    assert!(account.owns_minecraft_java);
    assert_eq!(sign_in, signed_in);
}

#[tokio::test]
async fn sync_provider_refusals_preserve_profile_ownership_and_sign_in() {
    let f = fixture().await;
    let before = f.directory.signed().unwrap();
    let other =
        json!({"id":"22345678123442348234123456789abc","name":"OtherPlayer","skins":[],"capes":[]});
    let bad = StatusCode::BAD_GATEWAY;
    let nothing = json!({"items":[]});
    for (profile_reply, entitlement_reply) in [
        ((bad, json!({})), (StatusCode::OK, nothing.clone())),
        (
            (StatusCode::OK, json!({})),
            (StatusCode::OK, nothing.clone()),
        ),
        ((StatusCode::OK, profile()), (bad, json!({}))),
        ((StatusCode::OK, profile()), (StatusCode::OK, json!({}))),
        ((StatusCode::OK, other), (StatusCode::OK, nothing)),
    ] {
        *f.provider.profile.lock().unwrap() = profile_reply;
        *f.provider.entitlements.lock().unwrap() = entitlement_reply;
        assert!(f.sync().await.is_err());
        assert_eq!(f.directory.signed().unwrap(), before);
    }
}

#[tokio::test]
async fn a_sync_that_was_overtaken_by_a_skin_change_does_not_undo_it() {
    let f = Arc::new(fixture().await);
    let (entered, entered_wait) = oneshot::channel();
    let (resume, resume_wait) = oneshot::channel();
    *f.provider.pause.lock().unwrap() = Some((entered, resume_wait));
    let pending = tokio::spawn({
        let f = f.clone();
        async move { f.sync().await }
    });
    entered_wait.await.unwrap();
    f.directory.add_offline("Steve").unwrap();
    let changed = MinecraftProfile::fixture(PROFILE, "Changed");
    f.directory.set_profile(&f.id, &changed).unwrap();
    resume.send(()).unwrap();
    pending.await.unwrap().unwrap();
    assert_eq!(f.account().name, "Changed");
    let chosen = f.directory.selected().unwrap().unwrap();
    assert_eq!(chosen.name, "Steve");
}
