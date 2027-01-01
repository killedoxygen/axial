use axial_minecraft::portable_path::PortableFileName;
use axial_minecraft::{
    AnalyzedMinecraftVersion, ManifestEntry, VersionManifest, analyze_minecraft_version,
    manifest_release_references,
};
use std::collections::HashSet;
use thiserror::Error;
use url::Url;

pub const MAX_MANIFEST_BYTES: usize = 8 << 20;
const MAX_MANIFEST_ENTRIES: usize = 16_384;

#[derive(Clone, Debug)]
pub struct CatalogVersion {
    pub id: String,
    pub meta: AnalyzedMinecraftVersion,
}

#[derive(Clone, Debug, Default)]
pub struct CatalogSnapshot {
    pub versions: Vec<CatalogVersion>,
    /// False when this is an older list, or none at all.
    pub fresh: bool,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum CatalogError {
    #[error("Minecraft versions are temporarily unavailable. Try again.")]
    Unavailable,
    #[error("The list of Minecraft versions could not be read. Try again.")]
    Malformed,
    #[error("This Minecraft version isn't in the list.")]
    UnknownVersion,
    #[error("The version request was cancelled.")]
    Cancelled,
    #[error("Axial is still finishing an installation.")]
    Busy,
}

/// A version as the provider lists it. Callers can't make one up.
#[derive(Clone, Debug)]
pub struct VersionDescriptor {
    entry: ManifestEntry,
}

impl VersionDescriptor {
    pub fn id(&self) -> &str {
        &self.entry.id
    }

    pub(crate) fn new(entry: ManifestEntry) -> Self {
        Self { entry }
    }
}

pub(crate) fn decode_manifest(bytes: &[u8]) -> Result<VersionManifest, CatalogError> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(CatalogError::Malformed);
    }
    let manifest: VersionManifest =
        serde_json::from_slice(bytes).map_err(|_| CatalogError::Malformed)?;
    if manifest.versions.len() > MAX_MANIFEST_ENTRIES {
        return Err(CatalogError::Malformed);
    }
    let mut ids = HashSet::new();
    let mut portable_ids = HashSet::new();
    for entry in &manifest.versions {
        let id = PortableFileName::new_exact(&entry.id).map_err(|_| CatalogError::Malformed)?;
        id.with_suffix(".json")
            .map_err(|_| CatalogError::Malformed)?;
        if !ids.insert(entry.id.as_str()) || !portable_ids.insert(id.key()) {
            return Err(CatalogError::Malformed);
        }
        if entry.kind.len() > 128
            || entry.kind.chars().any(char::is_control)
            || entry.release_time.len() > 128
            || entry.time.len() > 128
            || entry.sha1.len() != 40
            || !entry.sha1.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !metadata_url_allowed(&entry.url)
        {
            return Err(CatalogError::Malformed);
        }
    }
    for latest in [&manifest.latest.release, &manifest.latest.snapshot] {
        if !latest.is_empty() && !ids.contains(latest.as_str()) {
            return Err(CatalogError::Malformed);
        }
    }
    Ok(manifest)
}

pub(crate) fn metadata_url_allowed(raw: &str) -> bool {
    if raw.len() > 4096 {
        return false;
    }
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some("piston-meta.mojang.com" | "launchermeta.mojang.com" | "launcher.mojang.com")
        )
}

pub(crate) fn catalog_rows(manifest: &VersionManifest) -> Vec<CatalogVersion> {
    let releases = manifest_release_references(manifest);
    // Catalog order is Mojang's order.
    manifest
        .versions
        .iter()
        .map(|entry| CatalogVersion {
            id: entry.id.clone(),
            meta: analyze_minecraft_version(
                &entry.id,
                &entry.kind,
                &entry.release_time,
                None,
                &releases,
            ),
        })
        .collect()
}
