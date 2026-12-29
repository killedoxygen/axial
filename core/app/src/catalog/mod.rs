//! Minecraft catalog projections and exact provider descriptors.
//!
//! Structural metadata and loader identities remain the proven Minecraft leaf.
//! This boundary owns freshness and safe transport errors, without a second version parser.

mod model;

pub use model::{
    CatalogError, CatalogFailure, CatalogSnapshot, CatalogState, CatalogStateId, CatalogVersion,
    VersionDescriptor,
};

use crate::tasks::CancellationToken;
use axial_minecraft::fetch::{self, FetchError, Want};
use axial_minecraft::manifest::{self, MANIFEST_URL};
use axial_minecraft::{
    LoaderGameVersion, VersionManifest, enrich_loader_game_versions, manifest_release_references,
};
use model::{MAX_MANIFEST_BYTES, decode_manifest, snapshot_from};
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
    cache_hit: bool,
    failure: Option<CatalogFailure>,
}

impl Catalog {
    pub async fn snapshot(&self, library: &Path, cancel: &CancellationToken) -> CatalogSnapshot {
        match self.load_manifest(library, cancel).await {
            Ok(lookup) => snapshot_from(
                Some(&lookup.manifest),
                lookup.fresh,
                lookup.cache_hit,
                lookup.failure,
            ),
            Err(error) => snapshot_from(None, false, false, Some(error.failure())),
        }
    }

    /// Selection for a new install must be supported by a current catalog. The downloader still
    /// owns final authenticated installation; this descriptor is not a publication capability.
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

    /// Loader providers own stable hints and build availability; Minecraft interpretation and
    /// ordering are the same leaf functions used for Vanilla and installed records.
    pub async fn enrich_loader_versions(
        &self,
        library: &Path,
        versions: &mut Vec<LoaderGameVersion>,
        cancel: &CancellationToken,
    ) -> CatalogState {
        let lookup = self.load_manifest(library, cancel).await;
        let state = match &lookup {
            Ok(lookup) => {
                snapshot_from(
                    Some(&lookup.manifest),
                    lookup.fresh,
                    lookup.cache_hit,
                    lookup.failure,
                )
                .catalog_state
            }
            Err(error) => snapshot_from(None, false, false, Some(error.failure())).catalog_state,
        };
        let mut order = None;
        if let Ok(lookup) = lookup {
            let releases = manifest_release_references(&lookup.manifest);
            enrich_loader_game_versions(versions, &lookup.manifest.versions, &releases);
            order = Some(
                lookup
                    .manifest
                    .versions
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| (entry.id.clone(), index))
                    .collect::<HashMap<_, _>>(),
            );
        } else {
            enrich_loader_game_versions(versions, &[], &[]);
        }
        *versions = axial_minecraft::loaders::index::normalize_supported_versions(
            std::mem::take(versions),
            order.as_ref(),
        );
        state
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
                cache_hit: true,
                failure: None,
            });
        }
        match self.fetch_manifest(cancel).await {
            Ok((manifest, bytes)) => {
                let written = manifest::keep(library, &bytes);
                Ok(ManifestLookup {
                    manifest,
                    fresh: true,
                    cache_hit: false,
                    failure: written.err().map(|_| CatalogFailure::CacheUnavailable),
                })
            }
            Err(CatalogError::Cancelled) => Err(CatalogError::Cancelled),
            Err(error) => match kept {
                Ok((manifest, _)) => Ok(ManifestLookup {
                    manifest,
                    fresh: false,
                    cache_hit: true,
                    failure: Some(error.failure()),
                }),
                Err(CatalogError::Malformed) => Err(CatalogError::Malformed),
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
