//! The Minecraft versions and loader builds that can be installed.

mod model;

pub use model::{CatalogError, CatalogSnapshot, CatalogVersion, VersionDescriptor};

use crate::tasks::CancellationToken;
use axial_minecraft::fetch::{self, FetchError, Want};
use axial_minecraft::manifest::{self, MANIFEST_URL};
use axial_minecraft::{
    LoaderGameVersion, VersionManifest, enrich_loader_game_versions, manifest_release_entries,
};
use model::{MAX_MANIFEST_BYTES, catalog_rows, decode_manifest};
use std::collections::HashMap;
use std::path::Path;

pub struct Catalog {
    manifest_url: String,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            manifest_url: MANIFEST_URL.into(),
        }
    }
}

struct ManifestLookup {
    manifest: VersionManifest,
    fresh: bool,
}

impl Catalog {
    pub async fn snapshot(&self, library: &Path, cancel: &CancellationToken) -> CatalogSnapshot {
        match self.load_manifest(library, cancel).await {
            Ok(lookup) => CatalogSnapshot {
                versions: catalog_rows(&lookup.manifest),
                fresh: lookup.fresh,
            },
            Err(_) => CatalogSnapshot::default(),
        }
    }

    /// A new install needs a current catalog. The downloader still checks the files.
    pub async fn resolve_install(
        &self,
        library: &Path,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<VersionDescriptor, CatalogError> {
        let lookup = self.load_manifest(library, cancel).await?;
        if !lookup.fresh {
            return Err(CatalogError::Unavailable);
        }
        lookup
            .manifest
            .versions
            .into_iter()
            .find(|entry| entry.id == id)
            .map(VersionDescriptor::new)
            .ok_or(CatalogError::UnknownVersion)
    }

    /// Adds which loaders each version has and which builds they recommend, without the
    /// manifest if it can't be read. Only fails when it is cancelled.
    pub async fn enrich_loader_versions(
        &self,
        library: &Path,
        versions: &mut Vec<LoaderGameVersion>,
        cancel: &CancellationToken,
    ) -> Result<(), CatalogError> {
        let entries = match self.load_manifest(library, cancel).await {
            Ok(lookup) => lookup.manifest.versions,
            Err(CatalogError::Cancelled) => return Err(CatalogError::Cancelled),
            Err(_) => Vec::new(),
        };
        enrich_loader_game_versions(versions, &entries, &manifest_release_entries(&entries));
        let order: HashMap<_, _> = entries.into_iter().map(|entry| entry.id).zip(0..).collect();
        *versions = axial_minecraft::loaders::index::normalize_supported_versions(
            std::mem::take(versions),
            Some(&order),
        );
        Ok(())
    }

    async fn load_manifest(
        &self,
        library: &Path,
        cancel: &CancellationToken,
    ) -> Result<ManifestLookup, CatalogError> {
        if cancel.is_cancelled() {
            return Err(CatalogError::Cancelled);
        }
        let kept = manifest::kept(library)
            .map_err(|_| CatalogError::Unavailable)
            .and_then(|(bytes, is_new)| Ok((decode_manifest(&bytes)?, is_new)));
        if let Ok((manifest, true)) = kept {
            return Ok(ManifestLookup {
                manifest,
                fresh: true,
            });
        }
        match self.fetch_manifest(cancel).await {
            Ok((manifest, bytes)) => {
                // Without a copy on the disk it is only read again next time.
                let _ = manifest::keep(library, &bytes);
                Ok(ManifestLookup {
                    manifest,
                    fresh: true,
                })
            }
            Err(CatalogError::Cancelled) => Err(CatalogError::Cancelled),
            Err(error) => match kept {
                Ok((manifest, _)) => Ok(ManifestLookup {
                    manifest,
                    fresh: false,
                }),
                Err(_) => Err(error),
            },
        }
    }

    async fn fetch_manifest(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(VersionManifest, Vec<u8>), CatalogError> {
        let want = Want::new(&self.manifest_url, MAX_MANIFEST_BYTES as u64);
        let bytes = cancel
            .run(fetch::fetch(&want))
            .await
            .ok_or(CatalogError::Cancelled)?
            .map_err(|error| match error {
                FetchError::TooLarge { .. } => CatalogError::Malformed,
                _ => CatalogError::Unavailable,
            })?;
        Ok((decode_manifest(&bytes)?, bytes))
    }
}

#[cfg(test)]
pub(crate) mod tests;
