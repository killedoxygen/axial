//! The asset index: objects by hash, and the named folders of old versions.

use crate::download::DownloadError;
use crate::fetch::Hash;
use crate::portable_path::PortableRelativePath;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
pub(crate) struct AssetIndex {
    pub(crate) objects: HashMap<String, AssetObject>,
    #[serde(default, rename = "virtual")]
    virtual_tree: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Deserialize)]
pub(crate) struct AssetObject {
    pub(crate) hash: String,
    pub(crate) size: i64,
}

/// Where old clients read an index's objects by name instead of by hash.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyAssetLayout {
    /// `assets/virtual/<index id>` in the library, passed as `--assetsDir`.
    Virtual,
    /// `resources` in the game directory, which pre-1.6 clients read directly.
    Resources,
}

#[derive(Debug)]
pub struct LegacyAssetFile {
    pub path: PortableRelativePath,
    /// Lowercase hexadecimal SHA-1, naming `objects/<first two>/<hash>`.
    pub hash: String,
    pub sha1: [u8; 20],
    pub size: u64,
}

impl LegacyAssetFile {
    pub fn object_path(&self) -> String {
        object_path(&self.hash)
    }
}

#[derive(Debug)]
pub struct LegacyAssets {
    pub layout: LegacyAssetLayout,
    /// Sorted by path, and no two are the same name on some disk.
    pub files: Vec<LegacyAssetFile>,
}

impl AssetIndex {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, DownloadError> {
        Ok(serde_json::from_slice(bytes)?)
    }

    /// The named tree that the index requires, or `None` if its objects are only read by hash.
    /// As in Mojang's launcher, `map_to_resources` wins over `virtual`.
    pub(crate) fn named(&self) -> Result<Option<LegacyAssets>, DownloadError> {
        let layout = match (self.map_to_resources, self.virtual_tree) {
            (true, _) => LegacyAssetLayout::Resources,
            (false, true) => LegacyAssetLayout::Virtual,
            (false, false) => return Ok(None),
        };
        let mut paths = HashSet::with_capacity(self.objects.len());
        let mut files = Vec::with_capacity(self.objects.len());
        for (name, object) in &self.objects {
            let path = PortableRelativePath::new_exact(name)
                .map_err(|_| DownloadError::metadata("legacy asset path is unsafe"))?;
            if !paths.insert(path.key()) {
                return Err(DownloadError::metadata("two assets have the same name"));
            }
            let (sha1, size) = object.content()?;
            files.push(LegacyAssetFile {
                path,
                hash: hex::encode(sha1),
                sha1,
                size,
            });
        }
        files.sort_unstable_by(|left, right| left.path.as_str().cmp(right.path.as_str()));
        Ok(Some(LegacyAssets { layout, files }))
    }
}

impl AssetObject {
    pub(crate) fn content(&self) -> Result<([u8; 20], u64), DownloadError> {
        match (Hash::from_hex(&self.hash), u64::try_from(self.size)) {
            (Some(Hash::Sha1(sha1)), Ok(size)) => Ok((sha1, size)),
            _ => Err(DownloadError::metadata("an asset is not described well")),
        }
    }
}

/// The named files of an installed index.
pub fn legacy_assets(index: &[u8]) -> Result<Option<LegacyAssets>, DownloadError> {
    AssetIndex::parse(index)?.named()
}

/// Where the object with this name is, relative to the folder of the assets.
pub fn asset_object(index: &[u8], name: &str) -> Option<String> {
    let index = AssetIndex::parse(index).ok()?;
    let (sha1, _) = index.objects.get(name)?.content().ok()?;
    Some(object_path(&hex::encode(sha1)))
}

fn object_path(hash: &str) -> String {
    format!("objects/{}/{hash}", &hash[..2])
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12";

    fn index(flags: &str, objects: serde_json::Value) -> Vec<u8> {
        let mut index = serde_json::json!({ "objects": objects });
        for flag in flags.split(',').filter(|flag| !flag.is_empty()) {
            index[flag] = true.into();
        }
        serde_json::to_vec(&index).unwrap()
    }

    #[test]
    fn flags_select_the_tree_old_clients_read() {
        let objects = serde_json::json!({
            "sound/step.ogg": { "hash": HASH.to_uppercase(), "size": 3 },
            "icons/icon.png": { "hash": HASH, "size": 3 }
        });
        assert!(
            legacy_assets(&index("", objects.clone()))
                .unwrap()
                .is_none()
        );
        for (flags, layout) in [
            ("virtual", LegacyAssetLayout::Virtual),
            ("map_to_resources", LegacyAssetLayout::Resources),
            ("virtual,map_to_resources", LegacyAssetLayout::Resources),
        ] {
            let assets = legacy_assets(&index(flags, objects.clone()))
                .unwrap()
                .unwrap();
            assert_eq!(assets.layout, layout);
            let files = assets
                .files
                .iter()
                .map(|file| (file.path.as_str(), file.object_path(), file.size))
                .collect::<Vec<_>>();
            let object = format!("objects/2f/{HASH}");
            assert_eq!(
                files,
                [
                    ("icons/icon.png", object.clone(), 3),
                    ("sound/step.ogg", object, 3)
                ]
            );
        }
    }

    #[test]
    fn modern_index_does_not_project_its_objects() {
        let modern = br#"{"objects":{"../outside":{"hash":"not-a-digest","size":-1}}}"#;
        assert!(legacy_assets(modern).unwrap().is_none());
        assert!(matches!(
            legacy_assets(br#"{"objects":{},"virtual":"yes"}"#),
            Err(DownloadError::Metadata(_))
        ));
    }

    #[test]
    fn unsafe_or_aliasing_names_are_refused() {
        for objects in [
            serde_json::json!({ "../escape.ogg": { "hash": HASH, "size": 1 } }),
            serde_json::json!({
                "sounds/STEP.ogg": { "hash": HASH, "size": 1 },
                "sounds/step.ogg": { "hash": HASH, "size": 1 }
            }),
            serde_json::json!({ "a": { "hash": "a", "size": 1 } }),
        ] {
            assert!(legacy_assets(&index("virtual", objects)).is_err());
        }
    }
}
