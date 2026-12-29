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
    Ok(ask(url).await?.0)
}

async fn ask(url: &str) -> Result<(VersionManifest, Vec<u8>), DownloadError> {
    let bytes = fetch::fetch(&Want::new(url, MAX_MANIFEST_BYTES)).await?;
    Ok((serde_json::from_slice(&bytes)?, bytes))
}

/// The kept list if it is new, else the one of the server, and the old one if there is no answer.
pub(crate) async fn load(library: &Path, url: &str) -> Result<VersionManifest, DownloadError> {
    let kept = kept(library).ok().and_then(|(bytes, is_new)| {
        let manifest = serde_json::from_slice(&bytes).ok()?;
        Some((manifest, is_new))
    });
    if let Some((manifest, true)) = kept {
        return Ok(manifest);
    }
    match (ask(url).await, kept) {
        (Ok((manifest, bytes)), _) => {
            if let Err(error) = keep(library, &bytes) {
                tracing::debug!(kind = ?error.kind(), "The list of versions could not be kept");
            }
            Ok(manifest)
        }
        (Err(_), Some((manifest, _))) => Ok(manifest),
        (Err(error), None) => Err(error),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{response, serve};
    use std::time::SystemTime;

    fn manifest(release: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "latest": { "release": release, "snapshot": "25w21a" },
            "versions": [{
                "id": release,
                "type": "release",
                "url": format!("https://example.invalid/{release}.json"),
            }],
        }))
        .unwrap()
    }

    fn make_old(library: &Path) {
        let old = std::fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH);
        let kept = std::fs::File::options().write(true).open(file(library));
        kept.unwrap().set_times(old).unwrap();
    }

    #[tokio::test]
    async fn the_server_is_asked_once_the_kept_list_is_old() {
        let library = tempfile::tempdir().unwrap();
        keep(library.path(), &manifest("1.21.8")).unwrap();
        let server = serve(vec![response("200 OK", &[], &manifest("1.21.9"))]).await;
        let url = server.url("/versions.json");

        let new = load(library.path(), &url).await.unwrap();
        assert_eq!(new.latest.release, "1.21.8");

        make_old(library.path());
        let old = load(library.path(), &url).await.unwrap();
        assert_eq!(old.latest.release, "1.21.9");
        assert_eq!(kept(library.path()).unwrap(), (manifest("1.21.9"), true));
        assert_eq!(server.finish().len(), 1);
    }

    #[tokio::test]
    async fn without_an_answer_the_old_list_is_used() {
        for answer in [("404 Not Found", b"".as_slice()), ("200 OK", b"not a list")] {
            let library = tempfile::tempdir().unwrap();
            let server = serve(vec![
                response(answer.0, &[], answer.1),
                response(answer.0, &[], answer.1),
            ])
            .await;
            let url = server.url("/versions.json");
            assert!(load(library.path(), &url).await.is_err());

            keep(library.path(), &manifest("1.21.8")).unwrap();
            make_old(library.path());
            let kept = load(library.path(), &url).await.unwrap();
            assert_eq!(kept.latest.release, "1.21.8");
        }
    }
}
