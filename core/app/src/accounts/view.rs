//! Public account projections contain identity and readiness, never secrets.

use super::{
    microsoft::MinecraftProfile,
    model::{AccountError, AccountId, AccountKind, AccountRecord, AccountSnapshot, LaunchAuthMode},
    selection::CapturedAccount,
    session::{AuthError, AuthService, now_seconds},
    sign_in::SignIn,
};
use crate::{
    media::SkinVariant,
    public::CommandSummary,
    skins::delivery::{active_cape, current_skin},
};
use serde::Serialize;
use ts_rs::TS;

const STORAGE_UNAVAILABLE: &str = "Secure credential storage is unavailable.";
const OWNERSHIP_UNVERIFIED: &str =
    "The selected Microsoft account has not verified Minecraft Java ownership.";

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountActionState {
    pub state_id: &'static str,
    pub label: &'static str,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub success_summary: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountReadiness {
    pub msa_refresh_available: bool,
    pub minecraft_profile_ready: bool,
    pub minecraft_ownership_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub minecraft_token_expires_in: Option<u64>,
    pub online_mode_ready: bool,
    pub online_action: AccountActionState,
    pub refresh_action: AccountActionState,
    pub profile_sync_action: AccountActionState,
    /// Changing the Minecraft profile's skin or cape.
    pub skin_action: AccountActionState,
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
    #[serde(flatten)]
    pub identity: AccountRecord,
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_skin: Option<ProfileSkin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_cape_id: Option<String>,
    #[serde(flatten)]
    pub readiness: AccountReadiness,
    pub view_model: AccountViewModel,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountViewModel {
    pub detail: &'static str,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountListResponse {
    #[ts(type = "number")]
    pub revision: u64,
    #[ts(type = "number")]
    pub selection_revision: u64,
    pub active_account_id: Option<AccountId>,
    pub launch_auth_mode: LaunchAuthMode,
    /// Whether this build can open the Microsoft sign-in window.
    pub sign_in_available: bool,
    pub accounts: Vec<AccountView>,
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountCommandResponse {
    pub status: &'static str,
    #[ts(type = "number")]
    pub selection_revision: u64,
    pub account: AccountRecord,
    pub view_model: CommandSummary,
}

impl AccountCommandResponse {
    /// Names the account the command left at `account_id` in its committed snapshot.
    pub fn new(
        snapshot: AccountSnapshot,
        account_id: &str,
        status: &'static str,
        summary: &'static str,
    ) -> Result<Self, AccountError> {
        let account = snapshot
            .accounts
            .into_iter()
            .find(|account| account.account_id.as_str() == account_id)
            .ok_or(AccountError::NotFound)?;
        Ok(Self {
            status,
            selection_revision: snapshot.selection_revision,
            account,
            view_model: CommandSummary { summary },
        })
    }
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct AccountRemovedResponse {
    pub account_id: String,
    #[ts(type = "number")]
    pub selection_revision: u64,
    pub status: &'static str,
    pub view_model: CommandSummary,
}

impl AccountRemovedResponse {
    pub fn new(account_id: String, snapshot: &AccountSnapshot) -> Self {
        Self {
            account_id,
            selection_revision: snapshot.selection_revision,
            status: "account_removed",
            view_model: CommandSummary {
                summary: "Account removed.",
            },
        }
    }
}

/// The selected Microsoft account after a provider refresh or profile sync.
#[derive(Clone, Debug, Serialize, TS)]
pub struct ProfileRefreshResponse {
    pub account_id: String,
    pub minecraft_ownership_verified: bool,
    pub minecraft_profile: Option<MinecraftProfile>,
    pub minecraft_profile_ready: bool,
    #[ts(type = "number")]
    pub selection_revision: u64,
    pub status: &'static str,
    pub view_model: CommandSummary,
}

impl ProfileRefreshResponse {
    pub fn refreshed(capture: &CapturedAccount) -> Self {
        Self::new(capture, "refreshed", "Microsoft sign-in refreshed.")
    }

    pub fn synced(capture: &CapturedAccount) -> Self {
        Self::new(capture, "profile_synced", "Minecraft profile synced.")
    }

    fn new(capture: &CapturedAccount, status: &'static str, summary: &'static str) -> Self {
        Self {
            account_id: capture.account_id().into(),
            minecraft_ownership_verified: capture.owns_minecraft_java(),
            minecraft_profile: capture.profile().cloned(),
            minecraft_profile_ready: true,
            selection_revision: capture.selection_revision(),
            status,
            view_model: CommandSummary { summary },
        }
    }
}

impl AuthService {
    pub async fn account_list(
        &self,
        sign_in_available: bool,
    ) -> Result<AccountListResponse, AuthError> {
        let (snapshot, mut sign_ins) = self.directory().signed()?;
        let mut accounts = Vec::with_capacity(snapshot.accounts.len());
        for account in snapshot.accounts {
            let (sign_in, storage_unavailable) = match sign_ins.remove(account.account_id.as_str())
            {
                Some(sealed) => match self.seal.open(&account.account_id, sealed).await {
                    Ok(sign_in) => (sign_in, false),
                    Err(_) => (None, true),
                },
                None => (None, false),
            };
            let readiness = readiness(&account, sign_in.as_ref(), storage_unavailable);
            let detail = match account.kind {
                AccountKind::Offline => "Offline identity",
                AccountKind::Microsoft if storage_unavailable => STORAGE_UNAVAILABLE,
                AccountKind::Microsoft if readiness.online_mode_ready => {
                    "Microsoft account ready for online play"
                }
                AccountKind::Microsoft if !account.owns_minecraft_java => {
                    "This Microsoft account does not own Minecraft Java."
                }
                AccountKind::Microsoft if readiness.msa_refresh_available => {
                    "Refresh Microsoft sign-in before playing online"
                }
                AccountKind::Microsoft => "Sign in again to use this Microsoft account",
            };
            let profile = account.minecraft_profile.as_ref();
            accounts.push(AccountView {
                active: snapshot.active_account_id.as_ref() == Some(&account.account_id),
                profile_skin: profile.and_then(profile_skin),
                profile_cape_id: profile.and_then(active_cape).map(str::to_owned),
                readiness,
                identity: account,
                view_model: AccountViewModel { detail },
            });
        }
        Ok(AccountListResponse {
            revision: snapshot.revision,
            selection_revision: snapshot.selection_revision,
            active_account_id: snapshot.active_account_id,
            launch_auth_mode: snapshot.launch_auth_mode,
            sign_in_available,
            accounts,
        })
    }
}

fn profile_skin(profile: &MinecraftProfile) -> Option<ProfileSkin> {
    current_skin(profile).map(|skin| ProfileSkin {
        id: skin.id.clone(),
        url: skin.url.clone(),
        variant: SkinVariant::from_provider(&skin.variant),
    })
}

fn readiness(
    account: &AccountRecord,
    sign_in: Option<&SignIn>,
    storage_unavailable: bool,
) -> AccountReadiness {
    let microsoft = account.kind == AccountKind::Microsoft;
    let now = now_seconds();
    let game_expiry = sign_in.map(|s| s.game_expires_at.saturating_sub(now));
    let refresh = sign_in.is_some_and(|s| s.refresh_token.is_some());
    let owned = account.owns_minecraft_java;
    let ready = microsoft && owned && sign_in.is_some_and(|s| s.playable(now));
    let mut online_action = if ready {
        action(
            "online_ready",
            "Online ready",
            true,
            "",
            "Microsoft account verified. Online launch is ready.",
        )
    } else if refresh {
        action(
            "online_refresh_available",
            "Refresh available",
            true,
            "",
            "Microsoft sign-in can be refreshed for Online mode.",
        )
    } else if storage_unavailable {
        action(
            "online_credentials_unavailable",
            "Credentials unavailable",
            false,
            STORAGE_UNAVAILABLE,
            "",
        )
    } else {
        action(
            "online_sign_in_required",
            "Sign in required",
            false,
            if microsoft && !owned {
                OWNERSHIP_UNVERIFIED
            } else {
                "Sign in with Microsoft to use Online mode."
            },
            "",
        )
    };
    if microsoft && !owned && !storage_unavailable {
        online_action.detail = Some(OWNERSHIP_UNVERIFIED);
    }
    AccountReadiness {
        msa_refresh_available: refresh,
        minecraft_profile_ready: account.minecraft_profile.is_some(),
        minecraft_ownership_verified: owned && sign_in.is_some(),
        minecraft_token_expires_in: game_expiry,
        online_mode_ready: ready,
        online_action,
        refresh_action: action(
            "refresh_available",
            "Refresh sign-in",
            refresh,
            if storage_unavailable {
                STORAGE_UNAVAILABLE
            } else {
                "Sign in with Microsoft again to refresh this account."
            },
            "Microsoft sign-in refreshed.",
        ),
        profile_sync_action: action(
            "profile_sync_available",
            "Sync profile",
            microsoft && game_expiry.is_some_and(|expiry| expiry > 0),
            if storage_unavailable {
                STORAGE_UNAVAILABLE
            } else {
                "Refresh Microsoft sign-in before syncing this profile."
            },
            "Minecraft profile synced.",
        ),
        skin_action: action(
            "online_profile_ready",
            "Online profile ready",
            ready,
            if storage_unavailable {
                STORAGE_UNAVAILABLE
            } else if microsoft && !owned {
                OWNERSHIP_UNVERIFIED
            } else {
                "A verified Microsoft account is required for online profile actions."
            },
            "Minecraft profile updated.",
        ),
    }
}

fn action(
    state: &'static str,
    label: &'static str,
    enabled: bool,
    reason: &'static str,
    success: &'static str,
) -> AccountActionState {
    AccountActionState {
        state_id: state,
        label,
        enabled,
        disabled_reason: (!enabled).then_some(reason),
        detail: (!enabled).then_some(reason),
        success_summary: enabled.then_some(success),
    }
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
        directory
            .create_offline_with_preconditions("Steve", Default::default())
            .unwrap();
        let service = AuthService::new(directory, Seal::in_memory(), TaskOwner::new(8));
        let list = service.account_list(false).await.unwrap();
        let active = &list.accounts[0];
        assert_eq!(
            active.identity.minecraft_uuid(),
            "5627dd98e6be3c21b8a8e92344183641"
        );
        assert!(active.active);
        assert!(!active.readiness.online_mode_ready);
        assert!(!active.readiness.msa_refresh_available);
        assert!(!active.readiness.minecraft_profile_ready);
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
        let capture = started().login_fixture(player).await;
        let before = directory.signed().unwrap();
        assert!(started().launch_sign_in(&capture).await.is_ok());

        keyring.0.lock().unwrap().locked = true;
        let service = started();
        assert!(matches!(
            service.launch_sign_in(&capture).await,
            Err(AuthError::Keyring(_))
        ));
        assert!(matches!(
            service.refresh(capture).await,
            Err(AuthError::Keyring(_))
        ));
        let list = service.account_list(true).await.unwrap();
        assert_eq!(directory.signed().unwrap(), before);
        let active = &list.accounts[0];
        assert_eq!(active.identity, before.0.accounts[0]);
        assert!(active.active && list.sign_in_available);
        assert_eq!(list.launch_auth_mode, LaunchAuthMode::Online);
        let response = serde_json::to_value(active).unwrap();
        assert_eq!(response["view_model"]["detail"], STORAGE_UNAVAILABLE);
        assert_eq!(
            response["online_action"]["state_id"],
            "online_credentials_unavailable"
        );
        for field in [
            "online_action",
            "refresh_action",
            "profile_sync_action",
            "skin_action",
        ] {
            assert_eq!(response[field]["disabled_reason"], STORAGE_UNAVAILABLE);
            assert_eq!(response[field]["enabled"], false);
        }

        keyring.0.lock().unwrap().locked = false;
        let list = service.account_list(true).await.unwrap();
        assert!(list.accounts[0].readiness.online_mode_ready);
    }
}
