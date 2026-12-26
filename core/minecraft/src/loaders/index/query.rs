use super::cache::resolve_cached;
use super::normalize::{normalize_build_index, normalize_supported_versions};
use crate::loaders::api::{loader_components, parse_build_id};
use crate::loaders::providers;
use crate::loaders::types::{
    LoaderBuildRecord, LoaderCatalogState, LoaderComponentId, LoaderComponentRecord, LoaderError,
    LoaderGameVersion, LoaderVersionIndex,
};
use crate::manifest::{MANIFEST_URL, load};
use crate::version_meta::{enrich_loader_game_versions, manifest_release_entries};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const SUPPORTED_VERSIONS_TTL: Duration = Duration::from_secs(60 * 60);
const BUILD_INDEX_TTL: Duration = Duration::from_secs(30 * 60);

pub fn fetch_components() -> Vec<LoaderComponentRecord> {
    loader_components()
}

pub async fn fetch_supported_versions(
    library: &Path,
    component_id: LoaderComponentId,
) -> Result<(Vec<LoaderGameVersion>, LoaderCatalogState), LoaderError> {
    let live = providers::fetch_supported_versions(component_id);
    supported_versions(library, component_id, live, MANIFEST_URL).await
}

#[cfg(feature = "test-support")]
pub async fn fetch_fabric_game_versions_for_test(
    library: &Path,
    url: &str,
    manifest_url: Option<&str>,
) -> Result<(Vec<LoaderGameVersion>, LoaderCatalogState), LoaderError> {
    let live = providers::common::fetch_game_versions(url);
    let manifest_url = manifest_url.unwrap_or(MANIFEST_URL);
    supported_versions(library, LoaderComponentId::Fabric, live, manifest_url).await
}

async fn supported_versions(
    library: &Path,
    component_id: LoaderComponentId,
    live: impl Future<Output = Result<Vec<LoaderGameVersion>, LoaderError>>,
    manifest_url: &str,
) -> Result<(Vec<LoaderGameVersion>, LoaderCatalogState), LoaderError> {
    let name = supported_versions_cache_name(component_id);
    let (supported, manifest) = tokio::join!(
        resolve_cached(library, &name, SUPPORTED_VERSIONS_TTL, live),
        load(library, manifest_url),
    );
    let (mut versions, catalog) = supported?;
    let entries = manifest.map(|manifest| manifest.versions);
    let known = entries.as_deref().unwrap_or_default();
    enrich_loader_game_versions(&mut versions, known, &manifest_release_entries(known));
    let order = entries.as_deref().ok().map(catalog_version_order);
    let versions = normalize_supported_versions(versions, order.as_ref());
    Ok((versions, catalog))
}

pub async fn fetch_builds(
    library: &Path,
    component_id: LoaderComponentId,
    minecraft_version: &str,
) -> Result<(Vec<LoaderBuildRecord>, LoaderCatalogState), LoaderError> {
    let live = providers::fetch_build_index(component_id, minecraft_version);
    builds(library, component_id, minecraft_version, live).await
}

#[cfg(feature = "test-support")]
pub async fn fetch_fabric_builds_for_test(
    library: &Path,
    minecraft_version: &str,
    url: &str,
) -> Result<(Vec<LoaderBuildRecord>, LoaderCatalogState), LoaderError> {
    let live = providers::fetch_fabric_builds_from(url, minecraft_version);
    builds(library, LoaderComponentId::Fabric, minecraft_version, live).await
}

async fn builds(
    library: &Path,
    component_id: LoaderComponentId,
    minecraft_version: &str,
    live: impl Future<Output = Result<LoaderVersionIndex, LoaderError>>,
) -> Result<(Vec<LoaderBuildRecord>, LoaderCatalogState), LoaderError> {
    require_plain(minecraft_version)?;
    let name = build_index_cache_name(component_id, minecraft_version);
    let (index, catalog) = resolve_cached(library, &name, BUILD_INDEX_TTL, live).await?;
    Ok((normalize_build_index(index).builds, catalog))
}

/// An installation asks the server, because a kept list can name a build that is gone.
pub async fn resolve_build(
    component_id: LoaderComponentId,
    build_id: &str,
) -> Result<LoaderBuildRecord, LoaderError> {
    let minecraft_version = minecraft_version_of(component_id, build_id)?;
    let live = providers::fetch_build_index(component_id, &minecraft_version).await?;
    find_build(component_id, build_id, live)
}

#[cfg(feature = "test-support")]
pub async fn resolve_fabric_build_for_test(
    build_id: &str,
    url: &str,
) -> Result<LoaderBuildRecord, LoaderError> {
    let component_id = LoaderComponentId::Fabric;
    let minecraft_version = minecraft_version_of(component_id, build_id)?;
    let live = providers::fetch_fabric_builds_from(url, &minecraft_version).await?;
    find_build(component_id, build_id, live)
}

fn minecraft_version_of(
    component_id: LoaderComponentId,
    build_id: &str,
) -> Result<String, LoaderError> {
    let (_, minecraft_version, _) = parse_build_id(build_id)
        .filter(|(component, ..)| *component == component_id)
        .ok_or(LoaderError::InvalidBuildId)?;
    require_plain(&minecraft_version)?;
    Ok(minecraft_version)
}

fn find_build(
    component_id: LoaderComponentId,
    build_id: &str,
    index: LoaderVersionIndex,
) -> Result<LoaderBuildRecord, LoaderError> {
    normalize_build_index(index)
        .builds
        .into_iter()
        .find(|build| build.component_id == component_id && build.build_id == build_id)
        .ok_or_else(|| {
            LoaderError::BuildNotFound(format!("{} build {build_id}", component_id.short_key()))
        })
}

fn supported_versions_cache_name(component_id: LoaderComponentId) -> String {
    format!(
        "component-{}-supported-versions.json",
        component_id.short_key()
    )
}

fn build_index_cache_name(component_id: LoaderComponentId, minecraft_version: &str) -> String {
    let component = component_id.short_key();
    format!("component-{component}-builds-{minecraft_version}.json")
}

#[cfg(feature = "test-support")]
pub fn keep_builds_for_test(
    library: &Path,
    minecraft_version: &str,
    index: &LoaderVersionIndex,
    fetched_at_ms: i64,
) -> std::io::Result<()> {
    let name = build_index_cache_name(index.component_id, minecraft_version);
    keep_for_test(library, &name, index, fetched_at_ms)
}

#[cfg(feature = "test-support")]
pub fn keep_supported_versions_for_test(
    library: &Path,
    component_id: LoaderComponentId,
    versions: &[LoaderGameVersion],
    fetched_at_ms: i64,
) -> std::io::Result<()> {
    let name = supported_versions_cache_name(component_id);
    keep_for_test(library, &name, versions, fetched_at_ms)
}

#[cfg(feature = "test-support")]
fn keep_for_test(
    library: &Path,
    name: &str,
    value: impl serde::Serialize,
    fetched_at_ms: i64,
) -> std::io::Result<()> {
    let kept = crate::loaders::types::CachedCatalog {
        schema_version: crate::loaders::types::LOADER_CATALOG_SCHEMA_VERSION,
        fetched_at_ms,
        value,
    };
    super::cache::write(library, name, &kept)
}

/// The version becomes part of an address and of a file name.
fn require_plain(minecraft_version: &str) -> Result<(), LoaderError> {
    let is_plain = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ' ');
    if minecraft_version.is_empty()
        || minecraft_version != minecraft_version.trim()
        || minecraft_version.contains("..")
        || !minecraft_version.chars().all(is_plain)
    {
        return Err(LoaderError::InvalidMinecraftVersion);
    }
    Ok(())
}

fn catalog_version_order(entries: &[crate::manifest::ManifestEntry]) -> HashMap<String, usize> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id.clone(), index))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loaders::types::{
        LoaderArtifactKind, LoaderBuildMetadata, LoaderBuildSubjectKind, LoaderInstallSource,
        LoaderInstallStrategy, LoaderInstallability,
    };
    use crate::loaders::{build_id_for, installed_version_id_for};

    #[test]
    fn an_installation_takes_only_builds_that_the_server_offers() {
        let component_id = LoaderComponentId::Fabric;
        let build_id = build_id_for(component_id, "1.21.5", "0.16.14");
        assert_eq!(
            minecraft_version_of(component_id, &build_id).unwrap(),
            "1.21.5"
        );
        let offered = |builds| LoaderVersionIndex {
            component_id,
            builds,
        };
        let build = build_record(component_id, &build_id);
        assert_eq!(
            find_build(component_id, &build_id, offered(vec![build.clone()])).unwrap(),
            build
        );
        assert!(matches!(
            find_build(component_id, &build_id, offered(Vec::new())),
            Err(LoaderError::BuildNotFound(_))
        ));
        for unsafe_version in ["..", "a/b", " 1.21"] {
            let build_id = build_id_for(component_id, unsafe_version, "0.16.14");
            assert!(matches!(
                minecraft_version_of(component_id, &build_id),
                Err(LoaderError::InvalidMinecraftVersion | LoaderError::InvalidBuildId)
            ));
        }
        assert!(matches!(
            minecraft_version_of(LoaderComponentId::Quilt, &build_id),
            Err(LoaderError::InvalidBuildId)
        ));
    }

    fn build_record(component_id: LoaderComponentId, build_id: &str) -> LoaderBuildRecord {
        LoaderBuildRecord {
            subject_kind: LoaderBuildSubjectKind::LoaderBuild,
            component_id,
            component_name: component_id.display_name().to_string(),
            build_id: build_id.to_string(),
            minecraft_version: "1.21.5".to_string(),
            loader_version: "0.16.14".to_string(),
            version_id: installed_version_id_for(component_id, "1.21.5", "0.16.14")
                .expect("canonical installed version id"),
            build_meta: LoaderBuildMetadata::default(),
            strategy: LoaderInstallStrategy::FabricProfile,
            artifact_kind: LoaderArtifactKind::ProfileJson,
            installability: LoaderInstallability::Installable,
            install_source: LoaderInstallSource::ProfileJson {
                url: "https://example.invalid/profile.json".to_string(),
            },
        }
    }
}
