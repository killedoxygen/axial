//! Immutable account captures fence work which finishes after account changes.

use super::{
    directory::AccountDirectory,
    microsoft::MinecraftProfile,
    model::{AccountError, AccountId, AccountKind, AccountRecord, AccountSnapshot, LaunchAuthMode},
};

/// An absent Offline selection is valid launch context, not an account identity.
#[derive(Clone, Debug)]
pub(crate) struct CapturedSelection {
    account: Option<CapturedAccount>,
}

impl CapturedSelection {
    pub(crate) fn capture(directory: &AccountDirectory) -> Result<Self, AccountError> {
        let snapshot = directory.snapshot()?;
        let account = snapshot
            .active_account_id
            .as_ref()
            .map(|id| CapturedAccount::new(&snapshot, id.as_str()))
            .transpose()?;
        if account.is_none() && snapshot.launch_auth_mode != LaunchAuthMode::Offline {
            return Err(AccountError::NoSelection);
        }
        Ok(Self { account })
    }

    pub(crate) fn account(&self) -> Option<&CapturedAccount> {
        self.account.as_ref()
    }

    pub(crate) fn from_account(account: CapturedAccount) -> Self {
        Self {
            account: Some(account),
        }
    }

    /// A launch goes on while the same account is selected with the same
    /// sign-in. A new skin or player name changes neither.
    pub(crate) fn validate(&self, directory: &AccountDirectory) -> Result<(), AccountError> {
        let same = match (&self.account, Self::capture(directory)?.account) {
            (None, None) => true,
            (Some(before), Some(now)) => before.same_sign_in(&now),
            _ => false,
        };
        same.then_some(()).ok_or(AccountError::StaleCapture)
    }
}

/// Constructed by the directory only, never deserialized from an API request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedAccount {
    record: AccountRecord,
    selection_revision: u64,
    selected_account_id: Option<AccountId>,
    mode: LaunchAuthMode,
}

impl CapturedAccount {
    pub(super) fn new(snapshot: &AccountSnapshot, account_id: &str) -> Result<Self, AccountError> {
        let account_id = AccountId::parse(account_id)?;
        let record = snapshot
            .accounts
            .iter()
            .find(|a| a.account_id == account_id)
            .cloned()
            .ok_or(AccountError::NotFound)?;
        Ok(Self {
            record,
            selection_revision: snapshot.selection_revision,
            selected_account_id: snapshot.active_account_id.clone(),
            mode: snapshot.launch_auth_mode,
        })
    }

    pub fn account_id(&self) -> &str {
        self.record.account_id.as_str()
    }
    pub fn identity(&self) -> &AccountId {
        &self.record.account_id
    }
    pub fn kind(&self) -> AccountKind {
        self.record.kind
    }
    pub fn launch_auth_mode(&self) -> LaunchAuthMode {
        self.mode
    }
    pub fn display_name(&self) -> &str {
        &self.record.display_name
    }
    pub fn minecraft_uuid(&self) -> &str {
        self.record.minecraft_uuid()
    }
    pub fn login_id(&self) -> Option<&str> {
        self.record.login_id.as_deref()
    }
    pub fn profile(&self) -> Option<&MinecraftProfile> {
        self.record.minecraft_profile.as_ref()
    }
    pub fn owns_minecraft_java(&self) -> bool {
        self.record.owns_minecraft_java
    }
    pub fn selection_revision(&self) -> u64 {
        self.selection_revision
    }
    pub fn account_revision(&self) -> u64 {
        self.record.account_revision
    }
    pub fn profile_revision(&self) -> u64 {
        self.record.profile_revision
    }
    pub fn credential_revision(&self) -> u64 {
        self.record.credential_revision
    }

    fn same_sign_in(&self, other: &Self) -> bool {
        self.account_id() == other.account_id()
            && self.mode == other.mode
            && self.login_id() == other.login_id()
            && self.credential_revision() == other.credential_revision()
            && self.owns_minecraft_java() == other.owns_minecraft_java()
    }

    pub(super) fn validate(&self, snapshot: &AccountSnapshot) -> Result<(), AccountError> {
        if self.selection_revision != snapshot.selection_revision
            || self.selected_account_id != snapshot.active_account_id
            || self.mode != snapshot.launch_auth_mode
        {
            return Err(AccountError::StaleCapture);
        }
        self.validate_account(snapshot)
    }

    pub(super) fn validate_account(&self, snapshot: &AccountSnapshot) -> Result<(), AccountError> {
        if snapshot
            .accounts
            .iter()
            .any(|record| record == &self.record)
        {
            Ok(())
        } else {
            Err(AccountError::StaleCapture)
        }
    }
}
