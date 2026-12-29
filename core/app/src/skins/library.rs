//! Saved textures and metadata. Provider/account policy belongs to profile changes.
//!
//! Normalized PNGs are stored with their metadata in one SQLite transaction. No
//! request or persisted record supplies a file path to this feature.

use std::sync::Arc;

use axial_fs::FileTrouble;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize};

use crate::accounts::model::AccountId;
use crate::media::{MediaError, SkinVariant, normalize_skin_png};
use crate::storage::MetadataStore;

use super::store::{NewSkin, SavedSkinStore};

pub const LOCAL_UPLOAD_SOURCE: &str = "local_upload";
pub const DEFAULT_SKIN_SOURCE: &str = "minecraft_default_skin";
pub const PROFILE_SKIN_SOURCE: &str = "minecraft_profile_skin";
pub const USERNAME_SKIN_SOURCE: &str = "minecraft_username_skin";

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
pub struct SkinNormalizeResponse {
    pub texture_key: String,
    pub variant_suggestion: SkinVariant,
    pub normalized_data_url: String,
}

pub fn normalize_upload(bytes: &[u8]) -> Result<SkinNormalizeResponse, SkinLibraryError> {
    let normalized = normalize_skin_png(bytes)?;
    Ok(SkinNormalizeResponse {
        texture_key: crate::media::texture_key(&normalized.png_bytes),
        variant_suggestion: normalized.variant_suggestion,
        normalized_data_url: format!(
            "data:image/png;base64,{}",
            STANDARD.encode(&normalized.png_bytes)
        ),
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct SavedSkinRecord {
    pub texture_key: String,
    pub name: String,
    pub variant: SkinVariant,
    pub source: String,
    pub cape_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub applied_at: Option<String>,
    pub byte_size: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SavedSkinDeleteResult {
    Deleted(SavedSkinRecord),
    Applied,
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SkinLibraryError {
    #[error("Skin name is required and must contain at most 64 supported characters.")]
    InvalidName,
    #[error("Skin variant must be classic or slim.")]
    InvalidVariant,
    #[error("Skin source is not supported.")]
    InvalidSource,
    #[error("Invalid cape id.")]
    InvalidCape,
    #[error("Invalid texture key.")]
    InvalidTextureKey,
    #[error("Saved skin data is invalid and could not be loaded safely.")]
    InvalidData,
    #[error("Saved skin library has reached its size limit.")]
    Capacity,
    #[error("Another saved skin update conflicts with this operation. Try again.")]
    Conflict,
    #[error(transparent)]
    Files(FileTrouble),
    #[error(transparent)]
    Image(#[from] MediaError),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum CapeUpdate {
    #[default]
    Unchanged,
    Clear,
    Set(String),
}

impl CapeUpdate {
    pub(super) fn chosen(&self) -> Option<&str> {
        match self {
            Self::Set(id) => Some(id),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for CapeUpdate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<String>::deserialize(deserializer)
            .map(|value| value.map_or(Self::Clear, Self::Set))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateSavedSkinRequest {
    pub name: Option<String>,
    pub variant: Option<String>,
    #[serde(default)]
    pub cape_id: CapeUpdate,
}

#[derive(Clone, Debug, Default)]
pub struct SaveSkinOptions {
    pub name: String,
    pub variant: Option<SkinVariant>,
    pub cape_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ReplaceSkinOptions {
    pub name: Option<String>,
    pub variant: Option<SkinVariant>,
    pub cape_id: CapeUpdate,
}

#[derive(Clone)]
pub struct SavedSkinLibrary {
    pub(super) store: SavedSkinStore,
}

impl SavedSkinLibrary {
    pub fn new(metadata: Arc<MetadataStore>) -> Self {
        Self {
            store: SavedSkinStore::new(metadata),
        }
    }

    pub fn get(&self, texture_key: &str) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        self.store.get(&validate_texture_key(texture_key)?)
    }

    pub fn read_png(&self, texture_key: &str) -> Result<Option<Vec<u8>>, SkinLibraryError> {
        self.store.read_png(&validate_texture_key(texture_key)?)
    }

    pub fn save_upload(
        &self,
        bytes: &[u8],
        options: SaveSkinOptions,
        source: Option<&str>,
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        let source = validate_upload_source(source)?;
        let (skin, png) = prepare(bytes, options, source)?;
        self.store.save(skin, &png)
    }

    pub(super) fn save_from_profile(
        &self,
        bytes: &[u8],
        options: SaveSkinOptions,
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        let (skin, png) = prepare(bytes, options, PROFILE_SKIN_SOURCE)?;
        self.store.save(skin, &png)
    }

    pub(super) fn save_worn(
        &self,
        account_id: &AccountId,
        bytes: &[u8],
        options: SaveSkinOptions,
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        let (skin, png) = prepare(bytes, options, PROFILE_SKIN_SOURCE)?;
        self.store.save_worn(account_id, skin, &png)
    }

    pub(super) fn save_from_username(
        &self,
        bytes: &[u8],
        options: SaveSkinOptions,
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        let (skin, png) = prepare(bytes, options, USERNAME_SKIN_SOURCE)?;
        self.store.save(skin, &png)
    }

    pub(super) fn update_metadata(
        &self,
        texture_key: &str,
        update: UpdateSavedSkinRequest,
    ) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        let texture_key = validate_texture_key(texture_key)?;
        let name = update.name.as_deref().map(validate_name).transpose()?;
        let variant = update
            .variant
            .as_deref()
            .map(validate_variant)
            .transpose()?;
        let cape = validate_cape_update(&update.cape_id)?;
        self.store
            .update_metadata(&texture_key, name, variant, cape)
    }

    pub(super) fn replace_texture(
        &self,
        texture_key: &str,
        bytes: &[u8],
        options: ReplaceSkinOptions,
    ) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        let texture_key = validate_texture_key(texture_key)?;
        let name = options.name.as_deref().map(validate_name).transpose()?;
        let cape = validate_cape_update(&options.cape_id)?;
        let normalized = normalize_skin_png(bytes)?;
        let variant = options.variant.unwrap_or(normalized.variant_suggestion);
        self.store
            .replace_texture(&texture_key, name, variant, cape, &normalized.png_bytes)
    }

    pub(super) fn delete_unapplied(
        &self,
        texture_key: &str,
    ) -> Result<SavedSkinDeleteResult, SkinLibraryError> {
        self.store
            .delete_unapplied(&validate_texture_key(texture_key)?)
    }
}

fn prepare<'a>(
    bytes: &[u8],
    options: SaveSkinOptions,
    source: &'a str,
) -> Result<(NewSkin<'a>, Vec<u8>), SkinLibraryError> {
    let cape_id = options.cape_id.as_deref().map(validate_cape_id);
    let name = validate_name(&options.name)?;
    let normalized = normalize_skin_png(bytes)?;
    let skin = NewSkin {
        name,
        variant: options.variant.unwrap_or(normalized.variant_suggestion),
        source,
        cape_id: cape_id.transpose()?,
    };
    Ok((skin, normalized.png_bytes))
}

pub fn validate_name(value: &str) -> Result<String, SkinLibraryError> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 64
        || value
            .chars()
            .any(|value| value.is_control() || matches!(value, '/' | '\\'))
    {
        return Err(SkinLibraryError::InvalidName);
    }
    Ok(value.to_owned())
}

pub fn validate_variant(value: &str) -> Result<SkinVariant, SkinLibraryError> {
    match value.trim() {
        "" => Ok(SkinVariant::Classic),
        value if value.eq_ignore_ascii_case("classic") => Ok(SkinVariant::Classic),
        value if value.eq_ignore_ascii_case("slim") => Ok(SkinVariant::Slim),
        _ => Err(SkinLibraryError::InvalidVariant),
    }
}

pub fn validate_upload_source(value: Option<&str>) -> Result<&'static str, SkinLibraryError> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(LOCAL_UPLOAD_SOURCE),
        Some(DEFAULT_SKIN_SOURCE) => Ok(DEFAULT_SKIN_SOURCE),
        _ => Err(SkinLibraryError::InvalidSource),
    }
}

pub fn validate_cape_id(value: &str) -> Result<String, SkinLibraryError> {
    let value = value.trim();
    if value.is_empty() || value.len() > 80 || !portable_token(value) {
        return Err(SkinLibraryError::InvalidCape);
    }
    Ok(value.to_owned())
}

pub fn validate_texture_key(value: &str) -> Result<String, SkinLibraryError> {
    let value = value.trim();
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(SkinLibraryError::InvalidTextureKey);
    }
    Ok(value.to_owned())
}

pub fn default_profile_skin_name(profile_name: &str) -> String {
    format!("{} profile skin", profile_name.trim())
        .chars()
        .take(64)
        .collect()
}

pub fn default_username_skin_name(profile_name: &str) -> String {
    format!("{} skin", profile_name.trim())
        .chars()
        .take(64)
        .collect()
}

fn validate_cape_update(update: &CapeUpdate) -> Result<Option<Option<String>>, SkinLibraryError> {
    match update {
        CapeUpdate::Unchanged => Ok(None),
        CapeUpdate::Clear => Ok(Some(None)),
        CapeUpdate::Set(id) => Ok(Some(Some(validate_cape_id(id)?))),
    }
}

pub(super) fn portable_token(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cape_json_distinguishes_omitted_null_and_selection() {
        let omitted: UpdateSavedSkinRequest = serde_json::from_str("{}").unwrap();
        let clear: UpdateSavedSkinRequest = serde_json::from_str(r#"{"cape_id":null}"#).unwrap();
        let set: UpdateSavedSkinRequest =
            serde_json::from_str(r#"{"cape_id":"cape-one"}"#).unwrap();
        assert_eq!(omitted.cape_id, CapeUpdate::Unchanged);
        assert_eq!(clear.cape_id, CapeUpdate::Clear);
        assert_eq!(set.cape_id, CapeUpdate::Set("cape-one".into()));
    }

    #[test]
    fn metadata_validation_matches_retained_boundaries() {
        assert_eq!(validate_name("  My skin  ").unwrap(), "My skin");
        assert!(validate_name(&"é".repeat(64)).is_ok());
        for bad in ["", "   ", "../skin", "skin\\file", "skin\nfile"] {
            assert_eq!(validate_name(bad), Err(SkinLibraryError::InvalidName));
        }
        assert!(validate_name(&"a".repeat(65)).is_err());
        assert_eq!(validate_variant(" SLIM ").unwrap(), SkinVariant::Slim);
        assert_eq!(validate_variant("").unwrap(), SkinVariant::Classic);
        assert!(validate_upload_source(Some(PROFILE_SKIN_SOURCE)).is_err());
        assert_eq!(
            validate_upload_source(Some(DEFAULT_SKIN_SOURCE)).unwrap(),
            DEFAULT_SKIN_SOURCE
        );
        assert!(validate_cape_id("cape/secret").is_err());
        assert!(validate_texture_key(&"A".repeat(64)).is_err());
    }
}
