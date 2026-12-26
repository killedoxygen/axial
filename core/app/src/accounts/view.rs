//! What the interface shows of an account: who it is and what can be done with it, never a secret.

use super::{
    microsoft::MinecraftProfile,
    model::{Account, AccountId, AccountKind},
    session::{AuthError, AuthService, now_seconds},
    sign_in::SignIn,
};
use crate::{
    media::SkinVariant,
    skins::delivery::{active_cape, current_skin},
};
use serde::Serialize;
use ts_rs::TS;

const STORAGE_UNAVAILABLE: &str = "Secure credential storage is unavailable.";
const OWNERSHIP_UNVERIFIED: &str =
    "The selected Microsoft account has not verified Minecraft Java ownership.";

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountActionState {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_reason: Option<&'static str>,
}

/// The skin a Minecraft profile wears right now.
#[derive(Clone, Debug, Serialize, TS)]
pub struct ProfileSkin {
    pub id: String,
    pub url: String,
    pub variant: SkinVariant,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountView {
    pub account_id: AccountId,
    pub kind: AccountKind,
    pub display_name: String,
    /// Who plays when a game starts.
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub minecraft_profile: Option<MinecraftProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_skin: Option<ProfileSkin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_cape_id: Option<String>,
    /// It gets into the game without another word to Microsoft.
    pub online_mode_ready: bool,
    pub online_action: AccountActionState,
    pub refresh_action: AccountActionState,
    pub profile_sync_action: AccountActionState,
    /// Changing the Minecraft profile's skin or cape.
    pub skin_action: AccountActionState,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountListResponse {
    /// Whether this build can open the Microsoft sign-in window.
    pub sign_in_available: bool,
    pub accounts: Vec<AccountView>,
}

impl AuthService {
    pub async fn account_list(
        &self,
        sign_in_available: bool,
    ) -> Result<AccountListResponse, AuthError> {
        let mut accounts = Vec::new();
        for (account, sealed) in self.directory().signed()? {
            let (sign_in, storage_unavailable) = match sealed {
                Some(sealed) => match self.seal.open(&account.id, sealed).await {
                    Ok(sign_in) => (sign_in, false),
                    Err(_) => (None, true),
                },
                None => (None, false),
            };
            accounts.push(view(account, sign_in.as_ref(), storage_unavailable));
        }
        Ok(AccountListResponse {
            sign_in_available,
            accounts,
        })
    }
}

fn view(account: Account, sign_in: Option<&SignIn>, storage_unavailable: bool) -> AccountView {
    let microsoft = account.id.kind() == AccountKind::Microsoft;
    let unowned = microsoft && !account.owns_minecraft_java;
    let now = now_seconds();
    let refresh = sign_in.is_some_and(|sign_in| sign_in.refresh_token.is_some());
    let ready = account.owns_minecraft_java && sign_in.is_some_and(|sign_in| sign_in.playable(now));
    let signed_in = sign_in.is_some_and(|sign_in| sign_in.game_expires_at > now);
    let action = |enabled: bool, reason: &'static str| AccountActionState {
        enabled,
        disabled_reason: (!enabled).then_some(if storage_unavailable {
            STORAGE_UNAVAILABLE
        } else {
            reason
        }),
    };
    let owned_or = |reason| {
        if unowned {
            OWNERSHIP_UNVERIFIED
        } else {
            reason
        }
    };
    let profile = account.profile.as_ref();
    AccountView {
        kind: account.id.kind(),
        active: account.selected,
        profile_skin: profile.and_then(profile_skin),
        profile_cape_id: profile.and_then(active_cape).map(str::to_owned),
        online_mode_ready: ready,
        online_action: action(
            ready || refresh,
            owned_or("Sign in with Microsoft to use Online mode."),
        ),
        refresh_action: action(
            refresh,
            "Sign in with Microsoft again to refresh this account.",
        ),
        profile_sync_action: action(
            signed_in,
            "Refresh Microsoft sign-in before syncing this profile.",
        ),
        skin_action: action(
            ready,
            owned_or("A verified Microsoft account is required for online profile actions."),
        ),
        account_id: account.id,
        display_name: account.name,
        minecraft_profile: account.profile,
    }
}

fn profile_skin(profile: &MinecraftProfile) -> Option<ProfileSkin> {
    current_skin(profile).map(|skin| ProfileSkin {
        id: skin.id.clone(),
        url: skin.url.clone(),
        variant: SkinVariant::from_provider(&skin.variant),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{directory::AccountDirectory, keyring::MemoryKeyring, sign_in::Seal},
        storage::MetadataStore,
        tasks::TaskOwner,
    };
    use std::sync::Arc;

    fn directory() -> Arc<AccountDirectory> {
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        Arc::new(AccountDirectory::new(metadata).unwrap())
    }

    #[tokio::test]
    async fn an_offline_account_needs_no_sign_in() {
        let directory = directory();
        directory.add_offline("Steve").unwrap();
        let service = AuthService::new(directory, Seal::in_memory(), TaskOwner::new(8));
        let list = service.account_list(false).await.unwrap();
        let steve = &list.accounts[0];
        assert_eq!(steve.kind, AccountKind::Offline);
        assert_eq!(steve.display_name, "Steve");
        assert!(steve.active && !steve.online_mode_ready && !steve.skin_action.enabled);
        assert!(!list.sign_in_available);
    }

    #[tokio::test]
    async fn a_locked_keyring_keeps_the_account_and_says_so() {
        const PROFILE: &str = "12345678123442348234123456789abc";
        let directory = directory();
        let keyring = Arc::new(MemoryKeyring::default());
        let profile = uuid::Uuid::new_v4();
        let started = || {
            let seal = Seal::with(profile, keyring.clone());
            AuthService::new(directory.clone(), seal, TaskOwner::new(8))
        };
        let player = MinecraftProfile::fixture(PROFILE, "SavedPlayer");
        let account = started().login_fixture(player).await;
        let before = directory.signed().unwrap();
        assert!(started().ready_sign_in(&account.id).await.is_ok());

        keyring.0.lock().unwrap().locked = true;
        let service = started();
        assert!(matches!(
            service.ready_sign_in(&account.id).await,
            Err(AuthError::Keyring(_))
        ));
        let list = service.account_list(true).await.unwrap();
        assert_eq!(directory.signed().unwrap(), before);
        let shown = &list.accounts[0];
        assert!(shown.active && list.sign_in_available);
        assert_eq!(shown.display_name, "SavedPlayer");
        for action in [
            &shown.online_action,
            &shown.refresh_action,
            &shown.profile_sync_action,
            &shown.skin_action,
        ] {
            assert_eq!(action.disabled_reason, Some(STORAGE_UNAVAILABLE));
            assert!(!action.enabled);
        }

        keyring.0.lock().unwrap().locked = false;
        let list = service.account_list(true).await.unwrap();
        assert!(list.accounts[0].online_mode_ready);
    }
}
