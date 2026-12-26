//! The versions of Quilt.

use super::common::{
    QUILT_META_BASE, build_record, fetch_json, infer_loader_build_metadata, profile_install_source,
};
use crate::loaders::types::{
    LoaderComponentId, LoaderError, LoaderInstallStrategy, LoaderVersionIndex,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Build {
    loader: Loader,
}

#[derive(Deserialize)]
struct Loader {
    version: String,
}

pub async fn fetch_builds(minecraft_version: &str) -> Result<LoaderVersionIndex, LoaderError> {
    let url = format!("{QUILT_META_BASE}/loader/{minecraft_version}");
    let builds = fetch_json::<Vec<Build>>(&url).await?;
    let builds = builds.into_iter().map(|Build { loader }| {
        let meta = infer_loader_build_metadata(&loader.version, &[], false, false, None);
        let install = profile_install_source(
            QUILT_META_BASE,
            LoaderInstallStrategy::QuiltProfile,
            minecraft_version,
            &loader.version,
        )?;
        let version = loader.version;
        build_record(
            LoaderComponentId::Quilt,
            minecraft_version,
            version,
            meta,
            install,
        )
    });
    Ok(LoaderVersionIndex {
        component_id: LoaderComponentId::Quilt,
        builds: builds.collect::<Result<_, LoaderError>>()?,
    })
}
