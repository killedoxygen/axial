//! Mojang's list of versions, kept on disk for the time without a network.

use crate::download::DownloadError;
use crate::fetch::{self, Want};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const KEEP_FOR: Duration = Duration::from_secs(600);
const MAX_MANIFEST_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionManifest {
    pub latest: LatestVersions,
    pub versions: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub time: String,
    #[serde(rename = "releaseTime", default)]
    pub release_time: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(rename = "complianceLevel", default)]
    pub compliance_level: i32,
}

/// An installation asks the server, because a kept list can miss the newest version.
pub(crate) async fn fetch_fresh(url: &str) -> Result<VersionManifest, DownloadError> {
    let bytes = fetch::fetch(&Want::new(url, MAX_MANIFEST_BYTES)).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// The bytes that the server sent last, and whether they are new enough to do without it.
pub fn kept(library: &Path) -> io::Result<(Vec<u8>, bool)> {
    let path = file(library);
    let age = std::fs::metadata(&path)?.modified()?.elapsed();
    Ok((std::fs::read(path)?, age.is_ok_and(|age| age < KEEP_FOR)))
}

pub fn keep(library: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(library.join("cache"))?;
    axial_fs::write(&file(library), bytes)
}

fn file(library: &Path) -> PathBuf {
    library.join("cache/version_manifest_v2.json")
}
