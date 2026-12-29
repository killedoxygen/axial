pub(crate) mod common;
mod fabric;
mod forge;
mod neoforge;
mod quilt;

#[cfg(feature = "test-support")]
pub(crate) use fabric::fetch_builds_from as fetch_fabric_builds_from;

use crate::loaders::types::{
    LoaderComponentId, LoaderError, LoaderGameVersion, LoaderVersionIndex,
};

pub async fn fetch_supported_versions(
    component_id: LoaderComponentId,
) -> Result<Vec<LoaderGameVersion>, LoaderError> {
    let game = |base: &str| format!("{base}/game");
    match component_id {
        LoaderComponentId::Fabric => {
            common::fetch_game_versions(&game(common::FABRIC_META_BASE)).await
        }
        LoaderComponentId::Quilt => {
            common::fetch_game_versions(&game(common::QUILT_META_BASE)).await
        }
        LoaderComponentId::Forge => forge::fetch_game_versions().await,
        LoaderComponentId::NeoForge => neoforge::fetch_game_versions().await,
    }
}

pub async fn fetch_build_index(
    component_id: LoaderComponentId,
    minecraft_version: &str,
) -> Result<LoaderVersionIndex, LoaderError> {
    match component_id {
        LoaderComponentId::Fabric => fabric::fetch_builds(minecraft_version).await,
        LoaderComponentId::Quilt => quilt::fetch_builds(minecraft_version).await,
        LoaderComponentId::Forge => forge::fetch_builds(minecraft_version).await,
        LoaderComponentId::NeoForge => neoforge::fetch_builds(minecraft_version).await,
    }
}
