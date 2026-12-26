//! Signing in, renewing a sign-in and everything else that needs one.

use std::{
    future::Future,
    sync::{Arc, RwLock},
};
use tokio::sync::Mutex;

use super::{
    directory::AccountDirectory,
    keyring::KeyringUnavailable,
    microsoft::{
        self, MicrosoftAuthError, MicrosoftAuthErrorKind, MicrosoftLoginFlow,
        MicrosoftMinecraftSession,
    },
    model::{Account, AccountError, AccountId},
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
    #[error("Account work is unavailable while the application is closing.")]
    Unavailable,
}

#[derive(Clone)]
pub struct AuthService {
    directory: Arc<AccountDirectory>,
    pub(super) seal: Seal,
    tasks: TaskOwner,
    /// One renewal at a time: Microsoft replaces the token it renews.
    renewal: Arc<Mutex<()>>,
    account_removed: Arc<RwLock<Option<Arc<AccountRemovedObserver>>>>,
    profile_client: microsoft::ProfileClient,
}

type AccountRemovedObserver = dyn Fn(&str) + Send + Sync;

/// An account with its sign-in, as stored and as opened.
struct SignedIn {
    account: Account,
    sealed: Vec<u8>,
    sign_in: SignIn,
}

impl SignedIn {
    fn is_ready(&self) -> bool {
        self.account.owns_minecraft_java && self.sign_in.playable(now_seconds())
    }
}

impl AuthService {
    pub fn new(directory: Arc<AccountDirectory>, seal: Seal, tasks: TaskOwner) -> Self {
        Self {
            directory,
            seal,
            tasks,
            renewal: Arc::default(),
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

    fn notify_account_removed(&self, id: &AccountId) {
        let observer = self
            .account_removed
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(observer) = observer {
            observer(id.as_str());
        }
    }

    pub async fn begin_login(&self) -> Result<MicrosoftLoginFlow, AuthError> {
        self.retain(async { Ok(microsoft::begin_login().await?) })
            .await
    }

    pub async fn finish_login(
        &self,
        flow: MicrosoftLoginFlow,
        callback: url::Url,
    ) -> Result<(), AuthError> {
        let service = self.clone();
        self.retain(async move {
            let session = microsoft::finish_login(flow, &callback).await?;
            service.store_login(session).await.map(drop)
        })
        .await
    }

    async fn store_login(&self, session: MicrosoftMinecraftSession) -> Result<Account, AuthError> {
        let profile = session.game.profile;
        let sign_in = SignIn {
            refresh_token: session.oauth.refresh_token,
            game_token: session.game.access_token,
            game_expires_at: session.game.expires_at,
        };
        let id = AccountId::microsoft(&profile.id)?;
        let sealed = self.seal.close(&id, &sign_in).await?;
        Ok(self.directory.sign_in(&profile, &sealed)?)
    }

    async fn signed_in(&self, id: &AccountId) -> Result<SignedIn, AuthError> {
        let (account, sealed) = self.directory.get_signed(id)?;
        let sealed = sealed.ok_or(AuthError::SignInRequired)?;
        let sign_in = self.seal.open(id, sealed.clone()).await?;
        Ok(SignedIn {
            account,
            sealed,
            sign_in: sign_in.ok_or(AuthError::SignInRequired)?,
        })
    }

    /// Never renews by itself.
    pub async fn sign_in(&self, id: &AccountId) -> Result<SignIn, AuthError> {
        Ok(self.signed_in(id).await?.sign_in)
    }

    /// The account and a sign-in that gets into the game, renewed if it has to be.
    pub async fn ready_sign_in(&self, id: &AccountId) -> Result<(Account, SignIn), AuthError> {
        let mut signed = self.signed_in(id).await?;
        if !signed.is_ready() {
            let (service, id) = (self.clone(), id.clone());
            signed = self
                .retain(async move {
                    let _one = service.renewal.lock().await;
                    let signed = service.signed_in(&id).await?;
                    if signed.is_ready() {
                        return Ok(signed);
                    }
                    let refresh_token = signed.sign_in.refresh_token.as_deref();
                    let refresh_token = refresh_token.ok_or(AuthError::SignInRequired)?;
                    let renewal = microsoft::renew(refresh_token).await;
                    service.finish_renewal(signed, renewal).await
                })
                .await?;
        }
        Ok((signed.account, signed.sign_in))
    }

    /// The previous sign-in stays in use unless Microsoft refused it or its
    /// replacement is stored.
    async fn finish_renewal(
        &self,
        previous: SignedIn,
        renewal: Result<microsoft::Renewal, MicrosoftAuthError>,
    ) -> Result<SignedIn, AuthError> {
        let SignedIn {
            account,
            sealed: renewed,
            sign_in,
        } = previous;
        let (oauth, game) = match renewal {
            Err(error) if error.kind() == MicrosoftAuthErrorKind::GrantRefused => {
                self.directory.forget_sign_in(&account.id, &renewed)?;
                return Err(AuthError::SignInRequired);
            }
            renewal => renewal?,
        };
        let known = account.profile.clone().ok_or(AuthError::SignInRequired)?;
        let (sign_in, profile, owned, failure) = match game {
            Ok(game) => {
                let sign_in = SignIn {
                    refresh_token: oauth.refresh_token,
                    game_token: game.access_token,
                    game_expires_at: game.expires_at,
                };
                (sign_in, game.profile, true, None)
            }
            // Microsoft already replaced its token. Keep the new one without
            // extending game access.
            Err(error) => {
                let sign_in = SignIn {
                    refresh_token: oauth.refresh_token,
                    ..sign_in
                };
                let owned = account.owns_minecraft_java
                    && error.kind() != MicrosoftAuthErrorKind::OwnershipMissing;
                (sign_in, known, owned, Some(error))
            }
        };
        let sealed = self.seal.close(&account.id, &sign_in).await?;
        let account = self
            .directory
            .renew(&account, &renewed, &sealed, &profile, owned)?;
        match failure {
            Some(error) => Err(error.into()),
            None => Ok(SignedIn {
                account,
                sealed,
                sign_in,
            }),
        }
    }

    /// Asks Minecraft who the player is and whether they own the game.
    pub async fn sync_profile(&self, id: AccountId) -> Result<(), AuthError> {
        let service = self.clone();
        self.retain(async move {
            let SignedIn {
                account, sign_in, ..
            } = service.signed_in(&id).await?;
            if sign_in.game_expires_at <= now_seconds() {
                return Err(AuthError::SignInRequired);
            }
            let synced = service.profile_client.sync(&sign_in.game_token).await?;
            let owned = synced.owns_minecraft_java;
            Ok(service
                .directory
                .update_profile(&account, &synced.profile, owned)?)
        })
        .await
    }

    pub async fn remove(&self, id: AccountId) -> Result<(), AuthError> {
        let service = self.clone();
        self.change(move |accounts| {
            accounts.remove(&id)?;
            service.notify_account_removed(&id);
            Ok(())
        })
        .await
    }

    /// Changes the accounts, also when nobody waits for it any more.
    pub async fn change(
        &self,
        apply: impl FnOnce(&AccountDirectory) -> Result<(), AccountError> + Send + 'static,
    ) -> Result<(), AuthError> {
        let directory = self.directory.clone();
        self.retain(async move {
            tokio::task::spawn_blocking(move || apply(&directory))
                .await
                .map_err(|_| AuthError::Unavailable)?
                .map_err(AuthError::from)
        })
        .await
    }

    async fn retain<T: Send + 'static>(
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

pub(crate) fn now_seconds() -> u64 {
    time::UtcDateTime::now().unix_timestamp().max(0) as u64
}

#[cfg(test)]
impl AuthService {
    /// Signs this player in as Microsoft and Minecraft would.
    pub(crate) async fn login_fixture(&self, profile: microsoft::MinecraftProfile) -> Account {
        let session = tests::session(profile, "first");
        self.store_login(session).await.unwrap()
    }

    /// Minecraft says that this account does not own the game any more.
    pub(crate) fn unowned_fixture(&self, account: &Account) {
        let profile = account.profile.as_ref().unwrap();
        self.directory
            .update_profile(account, profile, false)
            .unwrap();
    }

    /// Microsoft renews the sign-in of this account.
    pub(crate) async fn renewal_fixture(&self, id: &AccountId) -> Result<Account, AuthError> {
        let previous = self.signed_in(id).await?;
        let renewed = tests::session(previous.account.profile.clone().unwrap(), "renewed");
        let renewed = self.finish_renewal(previous, tests::renewal(renewed));
        Ok(renewed.await?.account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{microsoft::MinecraftProfile, view::AccountView},
        storage::MetadataStore,
    };
    use std::time::Duration;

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

    async fn selected(service: &AuthService) -> AccountView {
        let list = service.account_list(false).await.unwrap();
        let mut accounts = list.accounts.into_iter();
        accounts.find(|account| account.active).unwrap()
    }

    #[tokio::test]
    async fn a_sign_in_is_ready_and_shows_no_token() {
        let service = service();
        let account = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let before = service.directory.signed().unwrap();
        let (ready, sign_in) = service.ready_sign_in(&account.id).await.unwrap();
        assert_eq!(ready, account);
        assert_eq!(sign_in.game_token(), "private-game-first");
        assert_eq!(service.directory.signed().unwrap(), before);
        let shown = selected(&service).await;
        assert!(shown.online_mode_ready);
        assert!(!serde_json::to_string(&shown).unwrap().contains("private-"));
    }

    #[tokio::test]
    async fn an_accepted_renewal_is_kept_while_axial_closes() {
        let service = service();
        let original = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let (worker, id) = (service.clone(), original.id.clone());
        let renewed = service.retain(async move {
            let _ = worker.tasks.shutdown(Duration::ZERO).await;
            worker.renewal_fixture(&id).await
        });
        renewed.await.unwrap();
        service
            .tasks
            .shutdown(Duration::from_secs(2))
            .await
            .unwrap();
        let sign_in = service.sign_in(&original.id).await.unwrap();
        assert_eq!(sign_in.game_token(), "private-game-renewed");
        assert!(matches!(
            service.sync_profile(original.id).await,
            Err(AuthError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn a_lost_key_keeps_the_accounts_until_each_signs_in_again() {
        let mut service = service();
        service.login_fixture(player(SECOND, "PlayerTwo")).await;
        let first = service.login_fixture(player(FIRST, "PlayerOne")).await;
        service.seal = Seal::in_memory();
        assert!(matches!(
            service.ready_sign_in(&first.id).await,
            Err(AuthError::SignInRequired)
        ));
        let ready = async || {
            let list = service.account_list(true).await.unwrap().accounts;
            let ready = list.iter().filter(|account| account.online_action.enabled);
            (list.len(), ready.count())
        };
        assert_eq!(ready().await, (2, 0));
        service.login_fixture(player(FIRST, "PlayerOne")).await;
        assert!(service.ready_sign_in(&first.id).await.is_ok());
        assert_eq!(ready().await, (2, 1));
    }

    #[tokio::test]
    async fn an_expired_sign_in_without_a_refresh_token_asks_for_a_new_one() {
        for remaining in [0, 15] {
            let service = service();
            let mut expiring = session(player(FIRST, "PlayerOne"), "expiring");
            expiring.oauth.refresh_token = None;
            expiring.game.expires_at = now_seconds() + remaining;
            let account = service.store_login(expiring).await.unwrap();
            let before = service.directory.signed().unwrap();
            assert!(matches!(
                service.ready_sign_in(&account.id).await,
                Err(AuthError::SignInRequired)
            ));
            assert_eq!(service.directory.signed().unwrap(), before);
        }
    }

    #[tokio::test]
    async fn a_renewal_never_brings_back_a_removed_account_or_its_old_sign_in() {
        let service = service();
        let account = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let renewed = || renewal(session(player(FIRST, "PlayerOne"), "late"));
        let late = service.signed_in(&account.id).await.unwrap();
        service.remove(account.id.clone()).await.unwrap();
        assert!(service.finish_renewal(late, renewed()).await.is_err());
        assert!(service.directory.list().unwrap().is_empty());

        service.login_fixture(player(FIRST, "PlayerOne")).await;
        let late = service.signed_in(&account.id).await.unwrap();
        service.login_fixture(player(FIRST, "PlayerOne")).await;
        assert!(service.finish_renewal(late, renewed()).await.is_err());
        let kept = service.sign_in(&account.id).await.unwrap();
        assert_eq!(kept.game_token(), "private-game-first");
    }

    #[tokio::test]
    async fn a_renewal_is_kept_after_another_account_was_chosen() {
        let service = service();
        let first = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let other = service.login_fixture(player(SECOND, "PlayerTwo")).await;
        service.renewal_fixture(&first.id).await.unwrap();
        let chosen = service.directory.selected().unwrap().unwrap();
        assert_eq!(chosen.id, other.id);
        let kept = service.sign_in(&first.id).await.unwrap();
        assert_eq!(kept.game_token(), "private-game-renewed");
    }

    #[tokio::test]
    async fn a_half_renewal_keeps_the_new_refresh_token_and_the_old_game_token() {
        let service = service();
        let account = service.store_login(expired("PlayerOne")).await.unwrap();
        let previous = service.signed_in(&account.id).await.unwrap();
        let oauth = session(player(FIRST, "PlayerOne"), "renewed").oauth;
        let error = MicrosoftAuthError::upstream(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            microsoft::MicrosoftAuthStep::MinecraftProfile,
        );
        assert!(matches!(
            service
                .finish_renewal(previous, Ok((oauth, Err(error))))
                .await,
            Err(AuthError::Provider(_))
        ));
        let kept = service.sign_in(&account.id).await.unwrap();
        assert_eq!(kept.game_token(), "private-game-expired");
        assert_eq!(kept.game_expires_at(), 1);
        assert_eq!(
            kept.refresh_token.as_deref(),
            Some("private-refresh-renewed")
        );
        assert!(selected(&service).await.refresh_action.enabled);
    }

    #[tokio::test]
    async fn only_a_refusal_by_microsoft_ends_the_sign_in() {
        let service = service();
        let account = service.store_login(expired("PlayerOne")).await.unwrap();
        let step = microsoft::MicrosoftAuthStep::OAuthRefresh;
        for status in [429, 503] {
            let status = reqwest::StatusCode::from_u16(status).unwrap();
            let outage = Err(MicrosoftAuthError::upstream(status, step));
            let previous = service.signed_in(&account.id).await.unwrap();
            assert!(matches!(
                service.finish_renewal(previous, outage).await,
                Err(AuthError::Provider(_))
            ));
            let kept = service.sign_in(&account.id).await.unwrap();
            assert_eq!(kept.game_token(), "private-game-expired");
        }

        let refusal = || {
            let kind = MicrosoftAuthErrorKind::GrantRefused;
            Err(MicrosoftAuthError::new(kind, step))
        };
        // An answer about the older sign-in never ends the renewed one.
        let older = service.signed_in(&account.id).await.unwrap();
        service.renewal_fixture(&account.id).await.unwrap();
        assert!(service.finish_renewal(older, refusal()).await.is_err());
        let current = service.signed_in(&account.id).await.unwrap();
        assert!(matches!(
            service.finish_renewal(current, refusal()).await,
            Err(AuthError::SignInRequired)
        ));
        let shown = selected(&service).await;
        assert_eq!(shown.display_name, "PlayerOne");
        assert!(!shown.refresh_action.enabled);
    }

    #[tokio::test]
    async fn lost_ownership_stays_until_a_renewal_finds_it_again() {
        let service = service();
        let account = service.login_fixture(player(FIRST, "PlayerOne")).await;
        let profile = account.profile.clone().unwrap();
        let directory = service.directory();
        directory.update_profile(&account, &profile, false).unwrap();
        directory
            .set_profile(&account.id, &player(FIRST, "UpdatedPlayer"))
            .unwrap();
        let shown = selected(&service).await;
        assert!(!shown.online_mode_ready);
        assert!(shown.refresh_action.enabled && shown.profile_sync_action.enabled);
        assert!(!shown.skin_action.enabled);
        service.renewal_fixture(&account.id).await.unwrap();
        let (ready, _) = service.ready_sign_in(&account.id).await.unwrap();
        assert!(ready.owns_minecraft_java);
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
            let accounts = directory.upgrade().unwrap().list().unwrap();
            assert!(accounts.iter().all(|account| account.id.as_str() != id));
            report.lock().unwrap().push(id.to_owned());
        }));
        for account in [&first, &second] {
            service.remove(account.id.clone()).await.unwrap();
        }
        assert!(service.remove(first.id.clone()).await.is_err());
        assert_eq!(
            *removed.lock().unwrap(),
            [first.id.as_str(), second.id.as_str()]
        );
    }
}
