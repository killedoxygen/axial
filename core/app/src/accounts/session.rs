//! Account-bound online operations. Only explicit commands touch credentials;
//! construction never opens the OS keyring or calls a provider.

use std::{
    future::Future,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    credential_store::{
        CredentialError, CredentialFence, CredentialState, CredentialStore, RETAINED_STORE,
    },
    credentials::Credentials,
    directory::AccountDirectory,
    microsoft::{
        self, MicrosoftAuthError, MicrosoftLoginFlow, MicrosoftMinecraftSession, MinecraftProfile,
    },
    model::{
        AccountError, AccountKind, AccountPreconditions, AccountSnapshot, MicrosoftIdentity,
        microsoft_account_id,
    },
    selection::CapturedAccount,
};
use crate::tasks::TaskOwner;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error(transparent)]
    Credentials(#[from] CredentialError),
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
    credentials: Arc<CredentialStore>,
    tasks: TaskOwner,
    // This gate joins each keyring acknowledgement to its metadata commit.
    // Provider network calls happen outside it; logout can fence a refresh.
    pub(super) mutation: Arc<Mutex<()>>,
    service: Uuid,
    account_removed: Arc<RwLock<Option<Arc<AccountRemovedObserver>>>>,
    profile_client: microsoft::ProfileClient,
}

type AccountRemovedObserver = dyn Fn(&str) + Send + Sync;

impl AuthService {
    pub fn new(
        directory: Arc<AccountDirectory>,
        credentials: Arc<CredentialStore>,
        tasks: TaskOwner,
    ) -> Self {
        Self {
            directory,
            credentials,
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
        let (credentials, profile) = split_session(result)?;
        let _gate = self.mutation.lock().await;
        let account_id = microsoft_account_id(&profile.id)?;
        let recorded_revision = self
            .validate_login(revision)?
            .accounts
            .iter()
            .find(|account| account.account_id.as_str() == account_id)
            .map_or(0, |account| account.credential_revision);
        let fence = self
            .credentials
            .begin_change(&account_id, recorded_revision)
            .await?;
        let receipt = self.credentials.save(&fence, credentials).await?;
        let login = Uuid::new_v4().to_string();
        let identity = identity(profile, login, receipt.revision(), true);
        match self.directory.commit_microsoft(revision, identity) {
            Ok(capture) => Ok(capture),
            Err(error) => {
                // The selection may change during OS I/O. Revoke only the
                // acknowledged candidate, never a newer login's credentials.
                let _ = self
                    .credentials
                    .delete(&account_id, Some(receipt.revision()))
                    .await;
                Err(error.into())
            }
        }
    }

    /// Secret output is private, non-serializable, and bound to the exact
    /// metadata credential revision. Reading never refreshes implicitly.
    pub async fn credentials(&self, capture: &CapturedAccount) -> Result<Credentials, AuthError> {
        let _gate = self.mutation.lock().await;
        self.credentials_inner(capture).await
    }

    async fn credentials_inner(&self, capture: &CapturedAccount) -> Result<Credentials, AuthError> {
        if capture.kind() != AccountKind::Microsoft {
            return Err(AccountError::NotMicrosoft.into());
        }
        self.directory.validate_account_capture(capture)?;
        let credentials = self
            .credentials_at(capture.account_id(), capture.credential_revision())
            .await?;
        self.directory.validate_account_capture(capture)?;
        Ok(credentials)
    }

    /// The store can be ahead: Axial may stop after it saved renewed credentials
    /// and before the directory recorded their revision.
    pub(super) async fn credentials_at(
        &self,
        account_id: &str,
        revision: u64,
    ) -> Result<Credentials, AuthError> {
        self.credentials
            .load(account_id)
            .await?
            .filter(|stored| stored.revision() >= revision)
            .map(|stored| stored.credentials)
            .ok_or(AuthError::SignInRequired)
    }

    pub async fn launch_credentials(
        &self,
        capture: &CapturedAccount,
    ) -> Result<Credentials, AuthError> {
        self.directory.validate_capture(capture)?;
        let credentials = self.credentials(capture).await?;
        self.validate_launch(capture, &credentials)?;
        Ok(credentials)
    }

    /// Check the live revision without reloading the credential blob.
    pub async fn credential_head_matches(
        &self,
        capture: &CapturedAccount,
    ) -> Result<(), AuthError> {
        let _gate = self.mutation.lock().await;
        self.directory.validate_account_capture(capture)?;
        self.check_head(capture).await?;
        Ok(self.directory.validate_account_capture(capture)?)
    }

    async fn check_head(&self, capture: &CapturedAccount) -> Result<(), AuthError> {
        let head = self.credentials.status(capture.account_id()).await?;
        if head.state != CredentialState::Ready || head.revision < capture.credential_revision() {
            return Err(AuthError::SignInRequired);
        }
        Ok(())
    }

    /// Recheck a launch's prior read against the live head and current selection.
    pub async fn revalidate_launch_credentials(
        &self,
        capture: &CapturedAccount,
        credentials: &Credentials,
    ) -> Result<(), AuthError> {
        let _gate = self.mutation.lock().await;
        self.directory.validate_capture(capture)?;
        self.check_head(capture).await?;
        self.validate_launch(capture, credentials)
    }

    fn validate_launch(
        &self,
        capture: &CapturedAccount,
        credentials: &Credentials,
    ) -> Result<(), AuthError> {
        if !capture.owns_minecraft_java() {
            return Err(AuthError::OwnershipMissing);
        }
        if !credentials.ready(capture.owns_minecraft_java(), now_seconds()) {
            return Err(AuthError::SignInRequired);
        }
        self.directory
            .validate_capture(capture)
            .map_err(AuthError::from)
    }

    pub async fn refresh(&self, capture: CapturedAccount) -> Result<CapturedAccount, AuthError> {
        let service = self.clone();
        self.retain(async move {
            service.directory.validate_capture(&capture)?;
            let (previous, fence) = {
                let _gate = service.mutation.lock().await;
                let previous = service.credentials_inner(&capture).await?;
                let fence = service
                    .credentials
                    .begin_change(capture.account_id(), capture.credential_revision())
                    .await?;
                (previous, fence)
            };
            service.directory.validate_capture(&capture)?;
            if previous.ready(capture.owns_minecraft_java(), now_seconds()) {
                return Ok(capture);
            }
            let refresh_token = previous
                .microsoft_refresh_token()
                .ok_or(AuthError::SignInRequired)?;
            let renewal = microsoft::renew(refresh_token).await;
            service
                .finish_refresh(&capture, &fence, &previous, renewal)
                .await
        })
        .await
    }

    /// The previous credentials stay in use unless Microsoft refused them or
    /// their replacement is stored.
    async fn finish_refresh(
        &self,
        capture: &CapturedAccount,
        fence: &CredentialFence,
        previous: &Credentials,
        renewal: Result<microsoft::Renewal, MicrosoftAuthError>,
    ) -> Result<CapturedAccount, AuthError> {
        let (oauth, result) = match renewal {
            Err(error) if error.kind() == microsoft::MicrosoftAuthErrorKind::GrantRefused => {
                let _gate = self.mutation.lock().await;
                self.credentials
                    .delete(capture.account_id(), Some(fence.replaces()))
                    .await?;
                return Err(AuthError::SignInRequired);
            }
            renewal => renewal?,
        };
        let (game, failure) = match result {
            Ok(game) => (game, None),
            // OAuth already rotated. Keep its replacement without extending game access.
            Err(error) => (
                microsoft::MinecraftSession {
                    access_token: previous.minecraft_access_token().to_owned(),
                    expires_at: previous.minecraft_expires_at(),
                    profile: capture.profile().ok_or(AuthError::SignInRequired)?.clone(),
                },
                Some(error),
            ),
        };
        let (credentials, profile) = split_session(MicrosoftMinecraftSession { oauth, game })?;
        let _gate = self.mutation.lock().await;
        self.directory.validate_account_capture(capture)?;
        if microsoft_account_id(&profile.id)? != capture.account_id() {
            return Err(AccountError::StaleCapture.into());
        }
        let owned = failure.as_ref().is_none_or(|error| {
            capture.owns_minecraft_java()
                && error.kind() != microsoft::MicrosoftAuthErrorKind::OwnershipMissing
        });
        let login = capture.login_id().ok_or(AuthError::SignInRequired)?;
        let receipt = self.credentials.save(fence, credentials).await?;
        let identity = identity(profile, login, receipt.revision(), owned);
        let refreshed = self
            .directory
            .refresh_account_microsoft(capture, identity)?;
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
            let credentials = service.credentials(&capture).await?;
            service.directory.validate_capture(&capture)?;
            if credentials.minecraft_expires_at() <= now_seconds() {
                return Err(AuthError::SignInRequired);
            }
            let synced = service
                .profile_client
                .sync(credentials.minecraft_access_token())
                .await?;
            let _gate = service.mutation.lock().await;
            service.credentials_inner(&capture).await?;
            let identity = identity(
                synced.profile,
                capture.login_id().ok_or(AuthError::SignInRequired)?,
                capture.credential_revision(),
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
        self.credentials_inner(capture).await?;
        microsoft::validate_profile(&profile)?;
        let identity = identity(
            profile,
            capture.login_id().ok_or(AuthError::SignInRequired)?,
            capture.credential_revision(),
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
        self.credentials_inner(capture).await?;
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
                let credentials = service.credentials_inner(&capture).await?;
                if !credentials.selectable(capture.owns_minecraft_java(), now_seconds()) {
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
                // Delete also revokes an in-flight refresh's fence.
                let receipt = service.credentials.delete(&account_id, None).await?;
                if receipt.cleanup_pending() {
                    return Err(CredentialError::CleanupPending.into());
                }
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
        for account in &snapshot.accounts {
            if account.kind != AccountKind::Microsoft {
                continue;
            }
            let Ok(credentials) = self
                .credentials_at(account.account_id.as_str(), account.credential_revision)
                .await
            else {
                continue;
            };
            if credentials.selectable(account.owns_minecraft_java, now_seconds()) {
                return self
                    .directory
                    .select_with_preconditions(
                        account.account_id.as_str(),
                        AccountPreconditions {
                            expected_selection_revision: Some(snapshot.selection_revision),
                            expected_account_revision: Some(account.account_revision),
                        },
                    )
                    .map_err(Into::into);
            }
        }
        Ok(snapshot)
    }

    pub(super) async fn retain<T: Send + 'static>(
        &self,
        operation: impl Future<Output = Result<T, AuthError>> + Send + 'static,
    ) -> Result<T, AuthError> {
        let store = self.credentials.clone();
        self.tasks
            .try_spawn((), move |_| RETAINED_STORE.scope(store, operation))
            .map_err(|_| AuthError::Unavailable)?
            .join()
            .await
            .map_err(|_| AuthError::Unavailable)?
    }
}

fn split_session(
    session: MicrosoftMinecraftSession,
) -> Result<(Credentials, MinecraftProfile), AuthError> {
    microsoft::validate_profile(&session.game.profile)?;
    let credentials = Credentials::new(
        session.oauth.access_token,
        session.oauth.refresh_token,
        session.oauth.expires_at,
        session.game.access_token,
        session.game.expires_at,
    )?;
    Ok((credentials, session.game.profile))
}

fn identity(
    profile: MinecraftProfile,
    login_id: impl Into<String>,
    credential_revision: u64,
    owns_minecraft_java: bool,
) -> MicrosoftIdentity {
    MicrosoftIdentity {
        login_id: login_id.into(),
        profile_id: profile.id.clone(),
        display_name: profile.name.clone(),
        credential_revision,
        profile,
        owns_minecraft_java,
    }
}

pub(crate) fn now_seconds() -> u64 {
    time::UtcDateTime::now().unix_timestamp().max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn active_account(service: &AuthService) -> crate::accounts::view::AccountView {
        service
            .account_list(false)
            .await
            .unwrap()
            .accounts
            .into_iter()
            .find(|account| account.active)
            .expect("selected account")
    }
    use crate::storage::MetadataStore;

    fn directory() -> Arc<AccountDirectory> {
        Arc::new(AccountDirectory::new(Arc::new(MetadataStore::in_memory().unwrap())).unwrap())
    }

    fn service() -> AuthService {
        let tasks = TaskOwner::new(32).unwrap();
        AuthService::new(
            directory(),
            Arc::new(CredentialStore::isolated_with_task_owner(tasks.clone())),
            tasks,
        )
    }

    fn provider_result(id: &str, name: &str, secret: &str) -> MicrosoftMinecraftSession {
        MicrosoftMinecraftSession {
            oauth: microsoft::OAuthToken {
                access_token: format!("msa-{secret}"),
                refresh_token: Some(format!("refresh-{secret}")),
                expires_at: now_seconds() + 3600,
                current_date: time::UtcDateTime::now(),
            },
            game: microsoft::MinecraftSession {
                access_token: format!("game-{secret}"),
                expires_at: now_seconds() + 3600,
                profile: MinecraftProfile {
                    id: id.into(),
                    name: name.into(),
                    skins: vec![],
                    capes: vec![],
                },
            },
        }
    }

    impl AuthService {
        pub(in crate::accounts) async fn login_fixture(
            &self,
            id: &str,
            name: &str,
        ) -> CapturedAccount {
            let result = provider_result(id, name, name);
            self.commit_login(self.directory.selection_revision().unwrap(), result)
                .await
                .unwrap()
        }
    }

    async fn begin_refresh(service: &AuthService, capture: &CapturedAccount) -> CredentialFence {
        service
            .credentials
            .begin_change(capture.account_id(), capture.credential_revision())
            .await
            .unwrap()
    }

    fn renewed(
        session: MicrosoftMinecraftSession,
    ) -> Result<microsoft::Renewal, MicrosoftAuthError> {
        Ok((session.oauth, Ok(session.game)))
    }

    const FIRST: &str = "12345678123442348234123456789abc";
    const SECOND: &str = "22345678123442348234123456789abc";

    #[tokio::test]
    async fn accepted_rotation_reconciles_lost_ack_during_shutdown() {
        let tasks = TaskOwner::new(1).unwrap();
        let (store, _, lose_ack) = CredentialStore::fault_fixture(tasks.clone());
        let service = AuthService::new(directory(), Arc::new(store), tasks.clone());
        let original = service.login_fixture(FIRST, "PlayerOne").await;
        let worker = service.clone();
        let next = service
            .retain(async move {
                let previous = worker.credentials(&original).await?;
                let fence = begin_refresh(&worker, &original).await;
                worker.tasks.close_admission();
                lose_ack();
                let result = provider_result(FIRST, "PlayerOne", "rotated");
                worker
                    .finish_refresh(&original, &fence, &previous, renewed(result))
                    .await
            })
            .await
            .unwrap();
        tasks.shutdown(Duration::from_secs(2)).await.unwrap();
        assert_eq!(next.credential_revision(), 2);
        assert_eq!(service.directory.capture_selected().unwrap(), next);
        assert!(matches!(
            service.credentials(&next).await,
            Err(AuthError::Credentials(CredentialError::Unavailable))
        ));
    }

    #[tokio::test]
    async fn reauthentication_after_keyring_loss_advances_past_the_database() {
        let mut service = service();
        service.login_fixture(FIRST, "PlayerOne").await;
        let old = service.login_fixture(FIRST, "PlayerOne").await;
        service.credentials = Arc::new(CredentialStore::isolated_for_tests());
        assert!(matches!(
            service.credentials(&old).await,
            Err(AuthError::SignInRequired)
        ));
        let replacement = service.login_fixture(FIRST, "PlayerOne").await;
        assert!(replacement.credential_revision() > old.credential_revision());
        assert_ne!(replacement.login_id(), old.login_id());
        assert!(service.launch_credentials(&replacement).await.is_ok());
    }

    #[tokio::test]
    async fn invalid_reauthentication_leaves_the_existing_login_usable() {
        let service = service();
        let original = service.login_fixture(FIRST, "PlayerOne").await;
        let expected = service.launch_credentials(&original).await.unwrap();
        for secret in ["x".repeat(23 * 1024), "bad token".into()] {
            let result = provider_result(FIRST, "PlayerOne", &secret);
            assert!(matches!(
                service
                    .commit_login(original.selection_revision(), result)
                    .await,
                Err(AuthError::Credentials(CredentialError::Malformed))
            ));
            assert_eq!(
                service.launch_credentials(&original).await.unwrap(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn provider_result_commits_credentials_before_metadata_and_projects_no_tokens() {
        let service = service();
        let capture = service.login_fixture(FIRST, "PlayerOne").await;
        assert_eq!(capture.credential_revision(), 1);
        assert_eq!(
            service
                .launch_credentials(&capture)
                .await
                .unwrap()
                .minecraft_access_token(),
            "game-PlayerOne"
        );
        let status = active_account(&service).await;
        assert!(status.readiness.online_mode_ready);
        let json = serde_json::to_string(&status).unwrap();
        for secret in [
            "msa-PlayerOne",
            "refresh-PlayerOne",
            "game-PlayerOne",
            "access_token",
            "refresh_token",
        ] {
            assert!(!json.contains(secret));
        }
    }

    #[tokio::test]
    async fn ready_selected_refresh_without_refresh_token_preserves_capture_and_credentials() {
        let service = service();
        let mut result = provider_result(FIRST, "PlayerOne", "ready");
        result.oauth.refresh_token = None;
        let original = service
            .commit_login(service.directory.selection_revision().unwrap(), result)
            .await
            .unwrap();
        let snapshot = service.directory.snapshot().unwrap();
        let credentials = service.launch_credentials(&original).await.unwrap();
        assert!(credentials.microsoft_refresh_token().is_none());
        let credential_status = service
            .credentials
            .status(original.account_id())
            .await
            .unwrap();
        assert_eq!(credential_status.state, CredentialState::Ready);

        let refreshed = service.refresh(original.clone()).await.unwrap();

        assert_eq!(refreshed, original);
        assert_eq!(service.directory.snapshot().unwrap(), snapshot);
        assert_eq!(
            service.launch_credentials(&refreshed).await.unwrap(),
            credentials
        );
        assert_eq!(
            service
                .credentials
                .status(refreshed.account_id())
                .await
                .unwrap(),
            credential_status
        );
    }

    #[tokio::test]
    async fn selected_refresh_requires_refresh_credentials_for_expired_or_near_expiry_tokens() {
        for remaining_seconds in [0, 15] {
            let service = service();
            let mut result = provider_result(FIRST, "PlayerOne", "expiring");
            result.oauth.refresh_token = None;
            result.game.expires_at = now_seconds() + remaining_seconds;
            let capture = service
                .commit_login(service.directory.selection_revision().unwrap(), result)
                .await
                .unwrap();
            let snapshot = service.directory.snapshot().unwrap();
            let credentials = service.credentials(&capture).await.unwrap();
            assert!(matches!(
                service.launch_credentials(&capture).await,
                Err(AuthError::SignInRequired)
            ));

            assert!(matches!(
                service.refresh(capture.clone()).await,
                Err(AuthError::SignInRequired)
            ));

            assert_eq!(service.directory.snapshot().unwrap(), snapshot);
            assert_eq!(service.credentials(&capture).await.unwrap(), credentials);
        }
    }

    #[tokio::test]
    async fn ready_refresh_preserves_selection_kind_and_shutdown_refusals() {
        let service = service();
        let mut result = provider_result(FIRST, "PlayerOne", "ready");
        result.oauth.refresh_token = None;
        result.oauth.expires_at = 1;
        let capture = service
            .commit_login(service.directory.selection_revision().unwrap(), result)
            .await
            .unwrap();
        service
            .directory
            .create_offline_with_preconditions(
                "Steve",
                crate::accounts::model::AccountPreconditions::default(),
            )
            .unwrap();
        assert!(matches!(
            service.refresh(capture.clone()).await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        assert!(matches!(
            service
                .refresh(service.directory.capture_selected().unwrap())
                .await,
            Err(AuthError::Account(AccountError::NotMicrosoft))
        ));
        let selected = service
            .select_account(capture.account_id().into(), AccountPreconditions::default())
            .await
            .unwrap();
        assert_eq!(
            selected.active_account_id.as_ref(),
            Some(capture.identity())
        );
        service.tasks.close_admission();
        assert!(matches!(
            service
                .refresh(service.directory.capture_selected().unwrap())
                .await,
            Err(AuthError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn account_switch_rejects_late_login_without_keyring_publication() {
        let service = service();
        let revision = service.directory.selection_revision().unwrap();
        service
            .directory
            .create_offline_with_preconditions(
                "Steve",
                crate::accounts::model::AccountPreconditions::default(),
            )
            .unwrap();
        assert!(matches!(
            service
                .commit_login(revision, provider_result(FIRST, "PlayerOne", "late"))
                .await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        assert_eq!(
            service.credentials.status(FIRST).await.unwrap().state,
            CredentialState::Absent
        );
    }

    #[tokio::test]
    async fn removal_revokes_refresh_and_old_completion_cannot_resurrect_relogin() {
        let service = service();
        let original = service.login_fixture(FIRST, "PlayerOne").await;
        let previous = service.credentials(&original).await.unwrap();
        let fence = begin_refresh(&service, &original).await;
        let obsolete = provider_result(FIRST, "PlayerOne", "obsolete");
        service
            .remove_account(
                original.account_id().into(),
                AccountPreconditions::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            service.credentials.status(FIRST).await.unwrap().state,
            CredentialState::Deleted
        );
        let replacement = service.login_fixture(FIRST, "PlayerOne").await;
        assert_ne!(original.login_id(), replacement.login_id());
        assert!(
            service
                .finish_refresh(&original, &fence, &previous, renewed(obsolete))
                .await
                .is_err()
        );
        assert_eq!(
            service
                .credentials(&replacement)
                .await
                .unwrap()
                .minecraft_access_token(),
            "game-PlayerOne"
        );
        assert!(
            service
                .with_account_capture(&original, || -> Result<(), AuthError> {
                    panic!("stale callback must not execute")
                })
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn completed_rotation_survives_selection_change_without_authorizing_the_old_launch() {
        let service = service();
        let original = service.login_fixture(FIRST, "PlayerOne").await;
        let previous = service.credentials(&original).await.unwrap();
        let fence = begin_refresh(&service, &original).await;
        let other = service.login_fixture(SECOND, "PlayerTwo").await;
        let result = provider_result(FIRST, "PlayerOne", "rotated");
        assert!(matches!(
            service
                .finish_refresh(&original, &fence, &previous, renewed(result))
                .await,
            Err(AuthError::Account(AccountError::StaleCapture))
        ));
        assert_eq!(
            service.directory.capture_selected().unwrap().account_id(),
            other.account_id()
        );
        let next = service.directory.capture(original.account_id()).unwrap();
        assert_eq!(next.login_id(), original.login_id());
        assert_eq!(
            service
                .credentials(&next)
                .await
                .unwrap()
                .microsoft_refresh_token(),
            Some("refresh-rotated")
        );
    }

    #[tokio::test]
    async fn downstream_failure_keeps_the_renewal_but_never_extends_game_access() {
        let service = service();
        let mut original = provider_result(FIRST, "PlayerOne", "expired");
        original.game.expires_at = 1;
        let capture = service.commit_login(0, original).await.unwrap();
        let previous = service.credentials(&capture).await.unwrap();
        let fence = begin_refresh(&service, &capture).await;
        let oauth = provider_result(FIRST, "PlayerOne", "rotated").oauth;
        let error = MicrosoftAuthError::upstream(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            microsoft::MicrosoftAuthStep::MinecraftProfile,
        );
        assert!(matches!(
            service
                .finish_refresh(&capture, &fence, &previous, Ok((oauth, Err(error))))
                .await,
            Err(AuthError::Provider(_))
        ));
        let next = service.directory.capture_selected().unwrap();
        let stored = service.credentials(&next).await.unwrap();
        assert_eq!(stored.minecraft_expires_at(), 1);
        assert_eq!(stored.microsoft_refresh_token(), Some("refresh-rotated"));
        assert!(matches!(
            service.launch_credentials(&next).await,
            Err(AuthError::SignInRequired)
        ));
        assert!(
            active_account(&service)
                .await
                .readiness
                .refresh_action
                .enabled
        );
    }

    #[tokio::test]
    async fn only_a_refusal_by_microsoft_ends_the_sign_in() {
        let service = service();
        let mut expired = provider_result(FIRST, "PlayerOne", "expired");
        expired.game.expires_at = 1;
        let capture = service.commit_login(0, expired).await.unwrap();
        let previous = service.credentials(&capture).await.unwrap();
        let step = microsoft::MicrosoftAuthStep::OAuthRefresh;
        for status in [429, 503] {
            let outage =
                MicrosoftAuthError::upstream(reqwest::StatusCode::from_u16(status).unwrap(), step);
            let fence = begin_refresh(&service, &capture).await;
            assert!(matches!(
                service
                    .finish_refresh(&capture, &fence, &previous, Err(outage))
                    .await,
                Err(AuthError::Provider(_))
            ));
            assert_eq!(service.credentials(&capture).await.unwrap(), previous);
            let readiness = active_account(&service).await.readiness;
            assert!(readiness.refresh_action.enabled);
        }

        // Axial stops after the keyring took the renewal, before the directory did.
        let fence = begin_refresh(&service, &capture).await;
        let (renewal, _) = split_session(provider_result(FIRST, "PlayerOne", "renewed")).unwrap();
        service.credentials.save(&fence, renewal).await.unwrap();
        assert_eq!(service.refresh(capture.clone()).await.unwrap(), capture);
        assert!(service.launch_credentials(&capture).await.is_ok());

        let refusal = || {
            let kind = microsoft::MicrosoftAuthErrorKind::GrantRefused;
            Err(MicrosoftAuthError::new(kind, step))
        };
        // An answer to the older token never ends the renewed sign-in.
        assert!(matches!(
            service
                .finish_refresh(&capture, &fence, &previous, refusal())
                .await,
            Err(AuthError::Credentials(CredentialError::Stale))
        ));
        let fence = begin_refresh(&service, &capture).await;
        assert!(matches!(
            service
                .finish_refresh(&capture, &fence, &previous, refusal())
                .await,
            Err(AuthError::SignInRequired)
        ));
        assert!(
            !active_account(&service)
                .await
                .readiness
                .refresh_action
                .enabled
        );
        let again = service.login_fixture(FIRST, "PlayerOne").await;
        assert!(service.launch_credentials(&again).await.is_ok());
    }

    #[tokio::test]
    async fn profile_completion_is_bound_to_identity_and_revisions() {
        let service = service();
        let capture = service.login_fixture(FIRST, "PlayerOne").await;
        service
            .directory
            .create_offline_with_preconditions(
                "Steve",
                crate::accounts::model::AccountPreconditions::default(),
            )
            .unwrap();
        let mut profile = capture.profile().unwrap().clone();
        profile.name = "NewName".into();
        let next = service
            .commit_profile(&capture, profile.clone())
            .await
            .unwrap();
        assert!(next.profile_revision() > capture.profile_revision());
        assert_eq!(
            service.directory.capture_selected().unwrap().display_name(),
            "Steve"
        );
        assert!(service.commit_profile(&capture, profile).await.is_err());
    }

    #[tokio::test]
    async fn profile_only_commit_preserves_negative_ownership_and_explicit_refresh_can_recheck() {
        let service = service();
        let original = service.login_fixture(FIRST, "PlayerOne").await;
        let credentials = service.credentials(&original).await.unwrap();
        let unowned = service
            .directory
            .refresh_microsoft(
                &original,
                identity(
                    original.profile().unwrap().clone(),
                    original.login_id().unwrap(),
                    original.credential_revision(),
                    false,
                ),
            )
            .unwrap();
        let mut profile = unowned.profile().unwrap().clone();
        profile.name = "UpdatedPlayer".into();
        let updated = service.commit_profile(&unowned, profile).await.unwrap();
        assert!(!updated.owns_minecraft_java());
        assert_eq!(
            updated.credential_revision(),
            original.credential_revision()
        );
        assert_eq!(service.credentials(&updated).await.unwrap(), credentials);
        assert!(matches!(
            service.launch_credentials(&updated).await,
            Err(AuthError::OwnershipMissing)
        ));
        let status = active_account(&service).await;
        assert!(!status.readiness.online_mode_ready);
        assert!(
            status.readiness.refresh_action.enabled && status.readiness.profile_sync_action.enabled
        );
        assert!(
            status
                .readiness
                .online_action
                .detail
                .unwrap()
                .contains("ownership")
        );
        let fence = begin_refresh(&service, &updated).await;
        let result = provider_result(FIRST, "UpdatedPlayer", "refreshed");
        let refreshed = service
            .finish_refresh(&updated, &fence, &credentials, renewed(result))
            .await
            .unwrap();
        assert!(refreshed.owns_minecraft_java());
        assert!(service.launch_credentials(&refreshed).await.is_ok());
    }

    #[tokio::test]
    async fn removal_notifies_only_committed_identities_and_logout_notifies_each_account() {
        let service = service();
        let first = service.login_fixture(FIRST, "PlayerOne").await;
        service.login_fixture(SECOND, "PlayerTwo").await;
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observer_output = observed.clone();
        let directory = Arc::downgrade(service.directory());
        service.set_account_removed_observer(Arc::new(move |id| {
            let snapshot = directory.upgrade().unwrap().snapshot().unwrap();
            assert!(
                snapshot
                    .accounts
                    .iter()
                    .all(|account| account.account_id.as_str() != id)
            );
            observer_output.lock().unwrap().push(id.to_owned());
        }));
        assert!(
            service
                .remove_account(
                    first.account_id().into(),
                    AccountPreconditions {
                        expected_selection_revision: Some(first.selection_revision()),
                        expected_account_revision: None,
                    }
                )
                .await
                .is_err()
        );
        assert!(observed.lock().unwrap().is_empty());
        service
            .remove_account(first.account_id().into(), AccountPreconditions::default())
            .await
            .unwrap();
        assert_eq!(observed.lock().unwrap().as_slice(), [first.account_id()]);
        service
            .remove_account(
                microsoft_account_id(SECOND).unwrap(),
                AccountPreconditions::default(),
            )
            .await
            .unwrap();
        let removed = observed.lock().unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(removed[1], microsoft_account_id(SECOND).unwrap());
    }
}
