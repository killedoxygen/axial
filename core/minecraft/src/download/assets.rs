//! The sounds and textures of a version, stored by their hash.

use super::DownloadError;
use crate::asset_index::{AssetIndex, LegacyAssetLayout, LegacyAssets};
use crate::files::{GameFile, GameFolder, Wanted};
use futures_util::{StreamExt, TryStreamExt, stream};
use std::collections::HashMap;

pub(super) const SOURCE: &str = "https://resources.download.minecraft.net";

pub(super) fn wanted(index: &AssetIndex, source: &str) -> Result<Vec<Wanted>, DownloadError> {
    let mut sizes = HashMap::new();
    for object in index.objects.values() {
        let (sha1, size) = object.content()?;
        if sizes.insert(sha1, size).is_some_and(|other| other != size) {
            return Err(DownloadError::metadata("a sound has two sizes"));
        }
    }
    let wanted = sizes.into_iter().map(|(sha1, size)| {
        let hash = hex::encode(sha1);
        let path = format!("{}/{hash}", &hash[..2]);
        Wanted {
            url: format!("{source}/{path}"),
            path: format!("assets/objects/{path}"),
            sha1: Some(hash),
            size: Some(size),
            ..Wanted::default()
        }
    });
    Ok(wanted.collect())
}

/// Old versions read their sounds by name from a folder of their own.
pub(super) async fn name(
    folder: &GameFolder,
    index: &str,
    named: &LegacyAssets,
    objects: &[GameFile],
) -> Result<Vec<GameFile>, DownloadError> {
    if named.layout != LegacyAssetLayout::Virtual {
        return Ok(Vec::new());
    }
    let objects: HashMap<_, _> = objects.iter().map(|file| (&file.sha1, file)).collect();
    let copies = named.files.iter().map(|file| {
        let object = objects.get(&file.hash).copied();
        let path = format!("assets/virtual/{index}/{}", file.path.as_str());
        async move {
            let object = object.ok_or_else(|| DownloadError::metadata("a sound is missing"))?;
            folder.copy(object, &path).await
        }
    });
    stream::iter(copies.collect::<Vec<_>>())
        .buffer_unordered(16)
        .try_collect()
        .await
}
