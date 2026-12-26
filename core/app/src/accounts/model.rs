//! Who plays. Sign-ins never enter these records.

use axial_minecraft::offline_uuid;
use serde::{Deserialize, Deserializer, Serialize};

use super::microsoft::MinecraftProfile;

/// The player as Minecraft knows them, and with that the kind of account.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, ts_rs::TS)]
#[serde(transparent)]
pub struct AccountId(String);

const OFFLINE: &str = "offline-";

impl AccountId {
    pub fn parse(value: &str) -> Result<Self, AccountError> {
        if let Some(uuid) = value.strip_prefix(OFFLINE) {
            if uuid.len() == 32
                && uuid
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Ok(Self(value.to_owned()));
            }
        } else if let Ok(uuid) = uuid::Uuid::parse_str(value) {
            return Ok(Self(uuid.hyphenated().to_string()));
        }
        Err(AccountError::InvalidInput("Account identity is invalid."))
    }

    /// Minecraft makes the id of an offline player from the name, so the same
    /// name is the same player with the same inventory again.
    pub fn offline(name: &str) -> Self {
        Self(format!("{OFFLINE}{}", offline_uuid(name)))
    }

    pub fn microsoft(profile_id: &str) -> Result<Self, AccountError> {
        uuid::Uuid::parse_str(profile_id)
            .map(|id| Self(id.hyphenated().to_string()))
            .map_err(|_| AccountError::InvalidInput("Minecraft profile identity is invalid."))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn kind(&self) -> AccountKind {
        if self.0.starts_with(OFFLINE) {
            AccountKind::Offline
        } else {
            AccountKind::Microsoft
        }
    }

    /// The id the game gets for this player.
    pub fn minecraft_uuid(&self) -> String {
        self.0.trim_start_matches(OFFLINE).replace('-', "")
    }
}

impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for AccountId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Offline,
    Microsoft,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    /// What Minecraft said last about the player of a Microsoft account.
    pub profile: Option<MinecraftProfile>,
    pub owns_minecraft_java: bool,
    /// Who plays when a game starts. At most one account does.
    pub selected: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("Account is not available.")]
    NotFound,
    #[error("Account changed. Refresh and try again.")]
    Changed,
    #[error("An account with this identity already exists.")]
    AlreadyExists,
    #[error("Account data is invalid. The existing data was preserved.")]
    InvalidStoredData,
    #[error("Could not save account changes. Check app data permissions and try again.")]
    Storage,
}

impl From<crate::storage::StorageError> for AccountError {
    fn from(error: crate::storage::StorageError) -> Self {
        tracing::warn!(%error, "account metadata operation failed");
        Self::Storage
    }
}

impl From<crate::storage::rusqlite::Error> for AccountError {
    fn from(error: crate::storage::rusqlite::Error) -> Self {
        crate::storage::StorageError::from(error).into()
    }
}

/// The offline player-name rule: 3 to 16 ASCII letters, digits or underscores.
/// Returns the trimmed name.
pub fn validate_username(raw: &str) -> Result<&str, AccountError> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(AccountError::InvalidInput("Enter a name."));
    }
    if value.len() < 3 {
        return Err(AccountError::InvalidInput("At least 3 characters."));
    }
    if value.len() > 16 {
        return Err(AccountError::InvalidInput("At most 16 characters."));
    }
    if !is_name_text(value) {
        return Err(AccountError::InvalidInput(
            "Letters, numbers, and underscores only.",
        ));
    }
    Ok(value)
}

/// The characters every Minecraft name uses, offline or provider-issued.
pub fn is_name_text(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offline_player_is_who_minecraft_makes_of_the_name() {
        let uuid = |name| AccountId::offline(name).minecraft_uuid();
        assert_eq!(uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
        assert_eq!(uuid("Steve"), "5627dd98e6be3c21b8a8e92344183641");
        assert_ne!(uuid("Steve"), uuid("steve"));
        let microsoft = AccountId::microsoft("12345678123442348234123456789abc").unwrap();
        assert_eq!(microsoft.kind(), AccountKind::Microsoft);
        assert_eq!(
            microsoft.minecraft_uuid(),
            "12345678123442348234123456789abc"
        );
    }

    #[test]
    fn validates_names_and_opaque_account_ids() {
        assert_eq!(validate_username("  Player_1  ").unwrap(), "Player_1");
        for name in [
            "",
            "ab",
            "abcdefghijklmnopq",
            "Player Name",
            "Pláyer",
            "../Steve",
        ] {
            assert!(validate_username(name).is_err());
        }
        let steve = AccountId::parse("offline-5627dd98e6be3c21b8a8e92344183641").unwrap();
        assert_eq!(steve, AccountId::offline("Steve"));
        assert_eq!(steve.kind(), AccountKind::Offline);
        assert!(AccountId::parse("../../profile").is_err());
    }
}
