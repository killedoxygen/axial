//! Signing in, renewing a sign-in and everything else that needs one.

use std::{
    future::Future,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    directory::AccountDirectory,
    keyring::KeyringUnavailable,
    microsoft::{
        self, MicrosoftAuthError, MicrosoftLoginFlow, MicrosoftMinecraftSession, MinecraftProfile,
    },
    model::{
        AccountError, AccountId, AccountKind, AccountPreconditions, AccountSnapshot,
        MicrosoftIdentity, microsoft_account_id,
    },
    selection::CapturedAccount,
    sign_in::{Seal, SignIn},
};
use crate::tasks::TaskOwner;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error(transparent)]
    Keyring(#[from] KeyringUnavailable),
    #[error(transparent)]
    Provider(#[from] MicrosoftAuthError),
    #[error("Sign in with Microsoft again to continue.")]
    SignInRequired,
    #[error("This Microsoft account does not own Minecraft Java.")]
    OwnershipMissing,
    #[error("Microsoft sign-in expired. Start sign-in again.")]
    LoginExpired,
    #[error("Account work is unavailable while the application is closing.")]
    Unavailable,
}

/// Kept by the native OAuth window owner, never deserialized from HTTP input.
pub struct PendingLogin {
    service: Uuid,
    selection_revision: u64,
    expires: Instant,
    flow: MicrosoftLoginFlow,
}

impl PendingLogin {
    pub fn auth_request_uri(&self) -> &str {
        self.flow.auth_request_uri()
    }
}

#[derive(Clone)]
pub struct AuthService {
    directory: Arc<AccountDirectory>,
    pub(super) seal: Seal,
    tasks: TaskOwner,
    /// Skin changes hold it while they compare an account and act on it.
    pub(super) mutation: Arc<Mutex<()>>,
    service: Uuid,
    account_removed: Arc<RwLock<Option<Arc<AccountRemovedObserver>>>>,
    profile_client: microsoft::ProfileClient,
}

type AccountRemovedObserver = dyn Fn(&str) + Send + Sync;

impl AuthService {
    pub fn new(directory: Arc<AccountDirectory>, seal: Seal, tasks: TaskOwner) -> Self {
        Self {
            directory,
            seal,
            tasks,
            mutation: Arc::default(),
            service: Uuid::new_v4(),
            account_removed: Arc::default(),
            profile_client: microsoft::ProfileClient::default(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_profile_endpoints_for_tests(mut self, base: &str) -> Self {
        self.profile_client = microsoft::ProfileClient::fixture(base);
        self
    }

    pub fn directory(&self) -> &Arc<AccountDirectory> {
        &self.directory
    }
    pub fn task_owner(&self) -> &TaskOwner {
        &self.tasks
    }

    /// Composition supplies an infallible, in-memory invalidation callback.
    /// Capture the consumer weakly to avoid an auth/profile-media owner cycle.
    /// Durable account references must instead cascade in the metadata commit.
    pub fn set_account_removed_observer(&self, observer: Arc<AccountRemovedObserver>) {
        *self
            .account_removed
            .write()
            .unwrap_or_else(|error| error.into_inner()) = Some(observer);
    }

    fn notify_account_removed(&self, account_id: &str) {
        let observer = self
            .account_removed
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(observer) = observer {
            observer(account_id);
        }
    }

    pub async fn begin_login(&self) -> Result<PendingLogin, AuthError> {
        let service = self.clone();
        self.retain(async move {
            let revision = service.directory.selection_revision()?;
            let flow = microsoft::begin_login().await?;
            service.validate_login(revision)?;
            Ok(PendingLogin {
                service: service.service,
                selection_revision: revision,
                expires: Instant::now() + Duration::from_secs(600),
                flow,
            })
        })
        .await
    }

    pub async fn finish_login(
        &self,
        pending: PendingLogin,
        callback: url::Url,
    ) -> Result<CapturedAccount, AuthError> {
        if pending.service != self.service || pending.expires <= Instant::now() {
            return Err(AuthError::LoginExpired);
        }
        let service = self.clone();
        self.retain(async move {
            service.validate_login(pending.selection_revision)?;
            let result = microsoft::finish_login(pending.flow, &callback).await?;
            service
                .commit_login(pending.selection_revision, result)
                .await
        })
        .await
    }

    fn validate_login(&self, revision: u64) -> Result<AccountSnapshot, AuthError> {
        let snapshot = self.directory.snapshot()?;
        if snapshot.selection_revision != revision {
            return Err(AccountError::StaleCapture.into());
        }
        Ok(snapshot)
    }

    async fn commit_login(
        &self,
        revision: u64,
        result: MicrosoftMinecraftSession,
    ) -> Result<CapturedAccount, AuthError> {
        let (sign_in, profile) = split_session(result)?;
        let account = AccountId::parse(&microsoft_account_id(&profile.id)?)?;
        let sealed = self.seal.close(&account, &sign_in).await?;
        let _gate = self.mutation.lock().await;
        let identity = identity(profile, Uuid::new_v4().to_string(), true);
        Ok(self
            .directory
            .commit_microsoft(revision, identity, &sealed)?)
    }

    /// Never renews by itself.
    pub async fn sign_in(&self, capture: &CapturedAccount) -> Result<SignIn, AuthError> {
        Ok(self.sealed_sign_in(capture).await?.1)
    }

    async fn sealed_sign_in(
        &self,
        capture: &CapturedAccount,
    ) -> Result<(Vec<u8>, SignIn), AuthError> {
        if capture.kind() != AccountKind::Microsoft {
            return Err(AccountError::NotMicrosoft.into());
        }
        let (snapshot, mut sign_ins) = self.directory.signed()?;
        capture.validate_account(&snapshot)?;
        let sealed = sign_ins
            .remove(capture.account_id())
            .ok_or(AuthError::SignInRequired)?;
        let opened = self.seal.open(capture.identity(), sealed.clone()).await?;
        Ok((sealed, opened.ok_or(AuthError::SignInRequired)?))
    }

    pub async fn launch_sign_in(&self, capture: &CapturedAccount) -> Result<SignIn, AuthError> {
        self.directory.validate_capture(capture)?;
        let sign_in = self.sign_in(capture).await?;
        if !capture.owns_minecraft_java() {
            return Err(AuthError::OwnershipMissing);
        }
        if !sign_in.playable(now_seconds()) {
            return Err(AuthError::SignInRequired);
        }
        Ok(sign_in)
    }

    pub async fn refresh(&self, capture: CapturedAccount) -> Result<CapturedAccount, AuthError> {
        let service = self.clone();
        self.retain(async move {
            service.directory.validate_capture(&capture)?;
            let (sealed, previous) = service.sealed_sign_in(&capture).await?;
            if capture.owns_minecraft_java() && previous.playable(now_seconds()) {
                return Ok(capture);
            }
            let refresh_token = previous
                .refresh_token
                .as_deref()
                .ok_or(AuthError::SignInRequired)?;
            let renewal = microsoft::renew(refresh_token).await;
            service
                .finish_refresh(&capture, &sealed, &previous, renewal)
                .await
        })
        .await
    }

    /// The previous sign-in stays in use unless Microsoft refused it or its
    /// replacement is stored.
    async fn finish_refresh(
        &self,
        capture: &CapturedAccount,
        sealed: &[u8],
        previous: &SignIn,
        renewal: Result<microsoft::Renewal, MicrosoftAuthError>,
    ) -> Result<CapturedAccount, AuthError> {
        let (oauth, result) = match renewal {
            Err(error) if error.kind() == microsoft::MicrosoftAuthErrorKind::GrantRefused => {
                self.directory
                    .forget_sign_in(capture.account_id(), sealed)?;
                return Err(AuthError::SignInRequired);
            }
            renewal => renewal?,
        };
        let (game, failure) = match result {
            Ok(game) => (game, None),
            // OAuth already rotated. Keep its replacement without extending game access.
            Err(error) => (
                microsoft::MinecraftSession {
                    access_token: previous.game_token.clone(),
                    expires_at: previous.game_expires_at,
                    profile: capture.profile().ok_or(AuthError::SignInRequired)?.clone(),
                },
                Some(error),
            ),
        };
        let (sign_in, profile) = split_session(MicrosoftMinecraftSession { oauth, game })?;
        if microsoft_account_id(&profile.id)? != capture.account_id() {
            return Err(AccountError::StaleCapture.into());
        }
        let owned = failure.as_ref().is_none_or(|error| {
            capture.owns_minecraft_java()
                && error.kind() != microsoft::MicrosoftAuthErrorKind::OwnershipMissing
        });
        let login = capture.login_id().ok_or(AuthError::SignInRequired)?;
        let renewed = self.seal.close(capture.identity(), &sign_in).await?;
        let _gate = self.mutation.lock().await;
        let identity = identity(profile, login, owned);
        let refreshed = self.directory.renew(capture, identity, sealed, &renewed)?;
        // This commit advances the whole directory exactly once. A concurrent
        // switch (including away and back) invalidates the requesting launch.
        if refreshed.selection_revision() != capture.selection_revision() + 1 {
            return Err(AccountError::StaleCapture.into());
        }
        match failure {
            Some(error) => Err(error.into()),
            None => Ok(refreshed),
        }
    }

    pub async fn sync_profile(
        &self,
        capture: CapturedAccount,
    ) -> Result<CapturedAccount, AuthError> {
        let service = self.clone();
        self.retain(async move {
            let sign_in = service.sign_in(&capture).await?;
            service.directory.validate_capture(&capture)?;
            if sign_in.game_expires_at <= now_seconds() {
                return Err(AuthError::SignInRequired);
            }
            let synced = service.profile_client.sync(&sign_in.game_token).await?;
            let _gate = service.mutation.lock().await;
            let identity = identity(
                synced.profile,
                capture.login_id().ok_or(AuthError::SignInRequired)?,
                synced.owns_minecraft_java,
            );
            service
                .directory
                .refresh_microsoft(&capture, identity)
                .map_err(Into::into)
        })
        .await
    }

    /// Used after an acknowledged skin/cape change and a provider profile read.
    pub async fn commit_profile(
        &self,
        capture: &CapturedAccount,
        profile: MinecraftProfile,
    ) -> Result<CapturedAccount, AuthError> {
        let _gate = self.mutation.lock().await;
        microsoft::validate_profile(&profile)?;
        let identity = identity(
            profile,
            capture.login_id().ok_or(AuthError::SignInRequired)?,
            capture.owns_minecraft_java(),
        );
        self.directory
            .refresh_account_microsoft(capture, identity)
            .map_err(Into::into)
    }

    /// The callback performs only short synchronous local metadata work. It is
    /// fenced against refresh, logout and profile commits for this service.
    pub async fn with_account_capture<T>(
        &self,
        capture: &CapturedAccount,
        apply: impl FnOnce() -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        let _gate = self.mutation.lock().await;
        self.sign_in(capture).await?;
        apply()
    }

    pub async fn select_account(
        &self,
        account_id: String,
        expected: AccountPreconditions,
    ) -> Result<AccountSnapshot, AuthError> {
        let service = self.clone();
        self.retain(async move {
            let _gate = service.mutation.lock().await;
            let capture = service.directory.capture_expected(&account_id, expected)?;
            if capture.kind() == AccountKind::Microsoft {
                let sign_in = service.sign_in(&capture).await?;
                if !selectable(&sign_in, capture.owns_minecraft_java()) {
                    return Err(AuthError::SignInRequired);
                }
            }
            service
                .directory
                .select_with_preconditions(&account_id, expected)
                .map_err(Into::into)
        })
        .await
    }

    pub async fn remove_account(
        &self,
        account_id: String,
        expected: AccountPreconditions,
    ) -> Result<AccountSnapshot, AuthError> {
        let service = self.clone();
        self.retain(async move {
            let _gate = service.mutation.lock().await;
            let capture = service.directory.capture_expected(&account_id, expected)?;
            let snapshot = if capture.kind() == AccountKind::Offline {
                service
                    .directory
                    .remove_offline_with_preconditions(&account_id, expected)?
            } else {
                service.directory.remove_microsoft(&capture)?
            };
            service.notify_account_removed(&account_id);
            service.select_fallback(snapshot).await
        })
        .await
    }

    async fn select_fallback(
        &self,
        snapshot: AccountSnapshot,
    ) -> Result<AccountSnapshot, AuthError> {
        if snapshot.active_account_id.is_some() {
            return Ok(snapshot);
        }
        let (snapshot, mut sign_ins) = self.directory.signed()?;
        for account in &snapshot.accounts {
            let id = &account.account_id;
            let Some(sealed) = sign_ins.remove(id.as_str()) else {
                continue;
            };
            let Ok(Some(sign_in)) = self.seal.open(id, sealed).await else {
                continue;
            };
            if selectable(&sign_in, account.owns_minecraft_java) {
                let expected = AccountPreconditions {
                    expected_selection_revision: Some(snapshot.selection_revision),
                    expected_account_revision: Some(account.account_revision),
                };
                return self
                    .directory
                    .select_with_preconditions(id.as_str(), expected)
                    .map_err(Into::into);
            }
        }
        Ok(snapshot)
    }

    pub(super) async fn retain<T: Send + 'static>(
        &self,
        operation: impl Future<Output = Result<T, AuthError>> + Send + 'static,
    ) -> Result<T, AuthError> {
        self.tasks
            .try_spawn((), move |_| operation)
            .map_err(|_| AuthError::Unavailable)?
            .join()
            .await
            .map_err(|_| AuthError::Unavailable)?
    }
}

fn split_session(
    session: MicrosoftMinecraftSession,
) -> Result<(SignIn, MinecraftProfile), AuthError> {
    microsoft::validate_profile(&session.game.profile)?;
    let sign_in = SignIn {
        refresh_token: session.oauth.refresh_token,
        game_token: session.game.access_token,
        game_expires_at: session.game.expires_at,
    };
    Ok((sign_in, session.game.profile))
}

/// It gets into the game, now or after a renewal.
fn selectable(sign_in: &SignIn, owns_minecraft_java: bool) -> bool {
    (owns_minecraft_java && sign_in.playable(now_seconds())) || sign_in.refresh_token.is_some()
}

fn identity(
    profile: MinecraftProfile,
    login_id: impl Into<String>,
    owns_minecraft_java: bool,
) -> MicrosoftIdentity {
    MicrosoftIdentity {
        login_id: login_id.into(),
        profile_id: profile.id.clone(),
        display_name: profile.name.clone(),
        profile,
        owns_minecraft_java,
    }
}

pub(crate) fn now_seconds() -> u64 {
    time::UtcDateTime::now().unix_timestamp().max(0) as u64
}

#[cfg(test)]
impl AuthService {
    /// Signs this player in as Microsoft and Minecraft would.
    pub(crate) async fn login_fixture(&self, profile: MinecraftProfile) -> CapturedAccount {
        let revision = self.directory.selection_revision().unwrap();
        let session = tests::session(profile, "first");
        self.commit_login(revision, session).await.unwrap()
    }

    /// Microsoft renews the sign-in of this account.
    pub(crate) async fn renewal_fixture(
        &self,
        capture: &CapturedAccount,
    ) -> Result<CapturedAccount, AuthError> {
        let (sealed, previous) = self.sealed_sign_in(capture).await?;
        let renewed = tests::session(capture.profile().unwrap().clone(), "renewed");
        self.finish_refresh(capture, &sealed, &previous, tests::renewal(renewed))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts::view::AccountView, storage::MetadataStore};

    const FIRST: &str = "12345678123442348234123456789abc";
    const SECOND: &str = "22345678123442348234123456789abc";

    fn player(id: &str, name: &str) -> MinecraftProfile {
        MinecraftProfile::fixture(id, name)
    }

    pub(super) fn session(profile: MinecraftProfile, secret: &str) -> MicrosoftMinecraftSession {
        MicrosoftMinecraftSession {
            oauth: microsoft::OAuthToken {
                access_token: format!("private-microsoft-{secret}"),
                refresh_token: Some(format!("private-refresh-{secret}")),
                current_date: time::UtcDateTime::now(),
            },
            game: microsoft::MinecraftSession {
                access_token: format!("private-game-{secret}"),
                expires_at: now_seconds() + 3600,
                profile,
            },
        }
    }

    pub(super) fn renewal(
        session: MicrosoftMinecraftSession,
    ) -> Result<microsoft::Renewal, MicrosoftAuthError> {
        Ok((session.oauth, Ok(session.game)))
    }

    fn expired(name: &str) -> MicrosoftMinecraftSession {
        let mut session = session(player(FIRST, name), "expired");
        session.game.expires_at = 1;
        session
    }

    fn service() -> AuthService {
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        let directory = Arc::new(AccountDirectory::new(metadata).unwrap());
        AuthService::new(directory, Seal::in_memory(), TaskOwner::new(32))
    }

    fn add_offline(service: &AuthService, name: &str) {
        service
            .directory
            .create_offline_with_preconditions(name, AccountPreconditions::default())
            .unwrap();
    }

    async fn selected(service: &AuthService) -> AccountView {
        let list = service.account_list(false).await.unwrap();
        list.accounts
            .into_iter()
            .find(|account| account.active)
            .expect("selected account")
    }

    #[tokio::test]
    async fn a_sign_in_is_ready_and_shows_no_token() {
        let service = service();
        let capture = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let sign_in = service.launch_sign_in(&capture).await.unwrap();
        assert_eq!(sign_in.game_token(), "private-game-first");
        let account = selected(&service).await;
        assert!(account.readiness.online_mode_ready);
        assert!(
            !serde_json::to_string(&account)
                .unwrap()
                .contains("private-")
        );
    }

    #[tokio::test]
    async fn an_accepted_renewal_is_kept_while_axial_closes() {
        let service = service();
        let original = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let worker = service.clone();
        let renewed = service.retain(async move {
            let _ = worker.tasks.shutdown(Duration::ZERO).await;
            worker.renewal_fixture(&original).await
        });
        let renewed = renewed.await.unwrap();
        service
            .tasks
            .shutdown(Duration::from_secs(2))
            .await
            .unwrap();
        let sign_in = service.sign_in(&renewed).await.unwrap();
        assert_eq!(sign_in.game_token(), "private-game-renewed");
        assert!(matches!(
            service.refresh(renewed).await,
            Err(AuthError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn a_lost_key_keeps_the_accounts_until_each_signs_in_again() {
        let mut service = service();
        service.login_fixture(player(SECOND, "PlayerTwo")).await;
        let old = service.login_fixture(player(FIRST, "PlayerOne")).await;
        service.seal = Seal::in_memory();
        assert!(matches!(
            service.sign_in(&old).await,
            Err(AuthError::SignInRequired)
        ));
        let before = service.account_list(true).await.unwrap();
        assert_eq!(before.accounts.len(), 2);
        assert!(before.accounts.iter().all(|account| {
            account.view_model.detail == "Sign in again to use this Microsoft account"
        }));
        let again = service.login_fixture(player(FIRST, "PlayerOne")).await;
        assert!(service.launch_sign_in(&again).await.is_ok());
        let after = service.account_list(true).await.unwrap();
        let ready = after.accounts.iter().map(|account| account.active);
        assert_eq!(ready.filter(|ready| *ready).count(), 1);
        assert_eq!(after.accounts.len(), 2);
    }

    #[tokio::test]
    async fn a_ready_sign_in_is_not_renewed() {
        let service = service();
        let mut only_game = session(player(FIRST, "PlayerOne"), "ready");
        only_game.oauth.refresh_token = None;
        let capture = service.commit_login(0, only_game).await.unwrap();
        let before = service.directory.signed().unwrap();
        assert_eq!(service.refresh(capture.clone()).await.unwrap(), capture);
        assert_eq!(service.directory.signed().unwrap(), before);
    }

    #[tokio::test]
    async fn an_expired_sign_in_without_a_refresh_token_asks_for_a_new_one() {
        for remaining in [0, 15] {
            let service = service();
            let mut expiring = session(player(FIRST, "PlayerOne"), "expiring");
            expiring.oauth.refresh_token = None;
            expiring.game.expires_at = now_seconds() + remaining;
            let capture = service.commit_login(0, expiring).await.unwrap();
            let before = service.directory.signed().unwrap();
            assert!(matches!(
                service.launch_sign_in(&capture).await,
                Err(AuthError::SignInRequired)
            ));
            assert!(matches!(
                service.refresh(capture).await,
                Err(AuthError::SignInRequired)
            ));
            assert_eq!(service.directory.signed().unwrap(), before);
        }
    }

    #[tokio::test]
    async fn only_the_selected_microsoft_account_is_renewed() {
        let service = service();
        let capture = service.login_fixture(player(FIRST, "PlayerOne")).await;
        add_offline(&service, "Steve");
        assert!(matches!(
            service.refresh(capture.clone()).await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        let offline = service.directory.capture_selected().unwrap();
        assert!(matches!(
            service.refresh(offline).await,
            Err(AuthError::Account(AccountError::NotMicrosoft))
        ));
        let chosen = service
            .select_account(capture.account_id().into(), AccountPreconditions::default())
            .await
            .unwrap();
        assert_eq!(chosen.active_account_id.as_ref(), Some(capture.identity()));
    }

    #[tokio::test]
    async fn a_late_sign_in_does_not_replace_the_chosen_account() {
        let service = service();
        let revision = service.directory.selection_revision().unwrap();
        add_offline(&service, "Steve");
        let late = session(player(FIRST, "PlayerOne"), "late");
        assert!(matches!(
            service.commit_login(revision, late).await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        assert_eq!(service.directory.snapshot().unwrap().accounts.len(), 1);
    }

    #[tokio::test]
    async fn a_renewal_never_brings_back_a_removed_account_or_its_old_sign_in() {
        let service = service();
        let original = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let (sealed, previous) = service.sealed_sign_in(&original).await.unwrap();
        let late = || renewal(session(player(FIRST, "PlayerOne"), "late"));
        service
            .remove_account(
                original.account_id().into(),
                AccountPreconditions::default(),
            )
            .await
            .unwrap();
        assert!(
            service
                .finish_refresh(&original, &sealed, &previous, late())
                .await
                .is_err()
        );
        assert!(service.directory.snapshot().unwrap().accounts.is_empty());

        let again = service.login_fixture(player(FIRST, "PlayerOne")).await;
        assert!(
            service
                .finish_refresh(&original, &sealed, &previous, late())
                .await
                .is_err()
        );
        let kept = service.sign_in(&again).await.unwrap();
        assert_eq!(kept.game_token(), "private-game-first");
        assert!(
            service
                .with_account_capture(&original, || -> Result<(), AuthError> {
                    panic!("the account was signed in again since")
                })
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_renewal_is_kept_after_another_account_was_chosen() {
        let service = service();
        let original = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let other = service.login_fixture(player(SECOND, "PlayerTwo")).await;
        assert!(matches!(
            service.renewal_fixture(&original).await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        let chosen = service.directory.capture_selected().unwrap();
        assert_eq!(chosen.account_id(), other.account_id());
        let first = service.directory.capture(original.account_id()).unwrap();
        let kept = service.sign_in(&first).await.unwrap();
        assert_eq!(
            kept.refresh_token.as_deref(),
            Some("private-refresh-renewed")
        );
    }

    #[tokio::test]
    async fn a_half_renewal_keeps_the_new_refresh_token_and_the_old_game_token() {
        let service = service();
        let capture = service.commit_login(0, expired("PlayerOne")).await.unwrap();
        let (sealed, previous) = service.sealed_sign_in(&capture).await.unwrap();
        let oauth = session(player(FIRST, "PlayerOne"), "renewed").oauth;
        let error = MicrosoftAuthError::upstream(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            microsoft::MicrosoftAuthStep::MinecraftProfile,
        );
        assert!(matches!(
            service
                .finish_refresh(&capture, &sealed, &previous, Ok((oauth, Err(error))))
                .await,
            Err(AuthError::Provider(_))
        ));
        let next = service.directory.capture_selected().unwrap();
        let kept = service.sign_in(&next).await.unwrap();
        assert_eq!(kept.game_token(), "private-game-expired");
        assert_eq!(kept.game_expires_at(), 1);
        assert_eq!(
            kept.refresh_token.as_deref(),
            Some("private-refresh-renewed")
        );
        assert!(selected(&service).await.readiness.refresh_action.enabled);
    }

    #[tokio::test]
    async fn only_a_refusal_by_microsoft_ends_the_sign_in() {
        let service = service();
        let capture = service.commit_login(0, expired("PlayerOne")).await.unwrap();
        let (sealed, previous) = service.sealed_sign_in(&capture).await.unwrap();
        let step = microsoft::MicrosoftAuthStep::OAuthRefresh;
        for status in [429, 503] {
            let status = reqwest::StatusCode::from_u16(status).unwrap();
            let outage = Err(MicrosoftAuthError::upstream(status, step));
            assert!(matches!(
                service
                    .finish_refresh(&capture, &sealed, &previous, outage)
                    .await,
                Err(AuthError::Provider(_))
            ));
            assert_eq!(service.sign_in(&capture).await.unwrap(), previous);
        }

        let refusal = || {
            let kind = microsoft::MicrosoftAuthErrorKind::GrantRefused;
            Err(MicrosoftAuthError::new(kind, step))
        };
        let renewed = service.renewal_fixture(&capture).await.unwrap();
        // An answer about the older sign-in never ends the renewed one.
        assert!(matches!(
            service
                .finish_refresh(&renewed, &sealed, &previous, refusal())
                .await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        let (sealed, previous) = service.sealed_sign_in(&renewed).await.unwrap();
        assert!(matches!(
            service
                .finish_refresh(&renewed, &sealed, &previous, refusal())
                .await,
            Err(AuthError::SignInRequired)
        ));
        let account = selected(&service).await;
        assert_eq!(account.identity.display_name, "PlayerOne");
        assert!(!account.readiness.refresh_action.enabled);
        let again = service.login_fixture(player(FIRST, "PlayerOne")).await;
        assert!(service.launch_sign_in(&again).await.is_ok());
    }

    #[tokio::test]
    async fn a_changed_profile_belongs_to_its_account_and_only_once() {
        let service = service();
        let capture = service.login_fixture(player(FIRST, "PlayerOne")).await;
        add_offline(&service, "Steve");
        let profile = player(FIRST, "NewName");
        let next = service
            .commit_profile(&capture, profile.clone())
            .await
            .unwrap();
        assert_eq!(next.display_name(), "NewName");
        let chosen = service.directory.capture_selected().unwrap();
        assert_eq!(chosen.display_name(), "Steve");
        assert!(service.commit_profile(&capture, profile).await.is_err());
    }

    #[tokio::test]
    async fn lost_ownership_stays_until_a_renewal_finds_it_again() {
        let service = service();
        let original = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let kept = service.sign_in(&original).await.unwrap();
        let login = original.login_id().unwrap();
        let unowned = identity(player(FIRST, "PlayerOne"), login, false);
        let unowned = service
            .directory
            .refresh_microsoft(&original, unowned)
            .unwrap();
        let updated = service
            .commit_profile(&unowned, player(FIRST, "UpdatedPlayer"))
            .await
            .unwrap();
        assert!(!updated.owns_minecraft_java());
        assert_eq!(service.sign_in(&updated).await.unwrap(), kept);
        assert!(matches!(
            service.launch_sign_in(&updated).await,
            Err(AuthError::OwnershipMissing)
        ));
        let readiness = selected(&service).await.readiness;
        assert!(!readiness.online_mode_ready);
        assert!(readiness.refresh_action.enabled && readiness.profile_sync_action.enabled);
        assert!(
            readiness
                .online_action
                .detail
                .unwrap()
                .contains("ownership")
        );
        let renewed = service.renewal_fixture(&updated).await.unwrap();
        assert!(renewed.owns_minecraft_java());
        assert!(service.launch_sign_in(&renewed).await.is_ok());
    }

    #[tokio::test]
    async fn every_removed_account_is_reported_once_it_is_gone() {
        let service = service();
        let first = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let second = service.login_fixture(player(SECOND, "PlayerTwo")).await;
        let removed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let report = removed.clone();
        let directory = Arc::downgrade(service.directory());
        service.set_account_removed_observer(Arc::new(move |id| {
            let accounts = directory.upgrade().unwrap().snapshot().unwrap().accounts;
            assert!(
                accounts
                    .iter()
                    .all(|account| account.account_id.as_str() != id)
            );
            report.lock().unwrap().push(id.to_owned());
        }));
        let stale = AccountPreconditions {
            expected_selection_revision: Some(first.selection_revision()),
            expected_account_revision: None,
        };
        let refused = service.remove_account(first.account_id().into(), stale);
        assert!(refused.await.is_err());
        assert!(removed.lock().unwrap().is_empty());
        for account in [&first, &second] {
            service
                .remove_account(account.account_id().into(), AccountPreconditions::default())
                .await
                .unwrap();
        }
        assert_eq!(
            *removed.lock().unwrap(),
            [first.account_id(), second.account_id()]
        );
    }
}
