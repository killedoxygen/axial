use super::*;
use crate::testing::{Reply, Server};
use axial_minecraft::managed_path::ManagedLibraryTestAuthority;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

pub(crate) fn manifest(entries: &[(&str, &str)]) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "latest": { "release": "", "snapshot": "" },
        "versions": entries.iter().map(|(id, kind)| json!({
            "id": id,
            "type": kind,
            "url": "https://piston-meta.mojang.com/v1/packages/0123456789012345678901234567890123456789/version.json",
            "sha1": "0123456789012345678901234567890123456789",
            "releaseTime": "2026-01-01T00:00:00+00:00"
        })).collect::<Vec<_>>()
    })).unwrap()
}

pub(crate) fn fixture_catalog(body: Vec<u8>) -> (Catalog, Server) {
    fixture(Reply::ok(body))
}

pub(crate) fn fixture(reply: Reply) -> (Catalog, Server) {
    let server = Server::start(vec![reply]);
    let catalog = Catalog {
        manifest_url: server.url("/manifest.json"),
    };
    (catalog, server)
}

fn make_cache_stale(root: &Path) {
    fs::OpenOptions::new()
        .write(true)
        .open(root.join("cache/version_manifest_v2.json"))
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH))
        .unwrap();
}

#[test]
fn all_retained_families_and_variants_have_backend_authored_labels() {
    let cases = [
        ("1.21.11", "release", "release", "stable"),
        ("1.7.10_pre4", "snapshot", "pre_release", "preview"),
        ("1.21.11-rc3", "snapshot", "release_candidate", "preview"),
        ("26.1-snapshot-9", "snapshot", "release_snapshot", "preview"),
        ("25w46a", "snapshot", "weekly_snapshot", "preview"),
        ("24w14potato", "snapshot", "potato_snapshot", "preview"),
        ("1.16_combat-3", "snapshot", "combat_test", "experimental"),
        (
            "1.18_experimentaI-snapshot-6",
            "snapshot",
            "experimental_snapshot",
            "experimental",
        ),
        (
            "1.19_deep_dark_experimental_snapshot-1",
            "snapshot",
            "deep_dark_experimental_snapshot",
            "experimental",
        ),
        ("b1.7.3", "old_beta", "old_beta", "legacy"),
        ("a1.2.6", "old_alpha", "old_alpha", "legacy"),
        ("classic-server-test", "old_beta", "old_beta", "legacy"),
        ("unrecognized-snapshot", "snapshot", "snapshot", "preview"),
        ("custom-id", "", "release", "unknown"),
    ];
    let bytes = manifest(&cases.iter().map(|row| (row.0, row.1)).collect::<Vec<_>>());
    let decoded = decode_manifest(&bytes).unwrap();
    let rows = snapshot_from(Some(&decoded), true, false, None).versions;
    for (row, expected) in rows.iter().zip(cases) {
        assert_eq!(row.id, expected.0, "catalog retains provider order");
        assert_eq!(row.meta.minecraft_meta.family, expected.2);
        assert_eq!(
            serde_json::to_value(row.meta.lifecycle.channel).unwrap(),
            expected.3
        );
        assert!(!row.meta.minecraft_meta.display_name.is_empty());
    }
    let variants = decode_manifest(&manifest(&[
        ("1.21.11_original", "release"),
        ("1.21.11_unobfuscated", "release"),
    ]))
    .unwrap();
    let rows = snapshot_from(Some(&variants), true, false, None).versions;
    assert_eq!(rows[0].meta.minecraft_meta.variant_kind, "original");
    assert_eq!(rows[1].meta.minecraft_meta.variant_kind, "unobfuscated");
    assert_eq!(rows[1].meta.minecraft_meta.display_name, "1.21.11");
    assert_eq!(rows[1].meta.minecraft_meta.display_hint, "Unobfuscated");
}

#[test]
fn invalid_provider_identity_and_metadata_sources_never_become_descriptors() {
    for id in ["../outside", "CON", "1.21.", "1.21/child"] {
        assert!(
            decode_manifest(&manifest(&[(id, "release")])).is_err(),
            "{id}"
        );
    }
    assert!(decode_manifest(&manifest(&[("1.21", "release"), ("1.21", "release")])).is_err());
    for url in [
        "http://piston-meta.mojang.com/a",
        "https://evil.test/a",
        "https://piston-meta.mojang.com.evil.test/a",
        "https://user:secret@piston-meta.mojang.com/a",
    ] {
        let mut value: Value = serde_json::from_slice(&manifest(&[("1.21", "release")])).unwrap();
        value["versions"][0]["url"] = url.into();
        assert!(decode_manifest(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    let mut value: Value = serde_json::from_slice(&manifest(&[("1.21", "release")])).unwrap();
    value["versions"][0]["sha1"] = "bad".into();
    assert!(decode_manifest(&serde_json::to_vec(&value).unwrap()).is_err());
    value["versions"][0]["sha1"] = "0123456789012345678901234567890123456789".into();
    value["latest"]["release"] = "missing".into();
    assert!(decode_manifest(&serde_json::to_vec(&value).unwrap()).is_err());
}

#[tokio::test]
async fn live_manifest_is_persisted_and_reused_by_a_new_catalog_instance() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let authority = ManagedLibraryTestAuthority::open(root.path()).unwrap();
    let new_release = "99.1";
    let (catalog, server) = fixture_catalog(manifest(&[(new_release, "release")]));
    let snapshot = catalog
        .snapshot(authority.operation(), &CancellationToken::new())
        .await;
    server.finish();
    assert_eq!(snapshot.catalog_state.state_id, CatalogStateId::Ready);
    assert!(!snapshot.catalog_state.cache_hit);
    assert_eq!(snapshot.versions[0].id, new_release);
    let restarted = Catalog::default();
    let cached = restarted
        .snapshot(authority.operation(), &CancellationToken::new())
        .await;
    assert!(cached.catalog_state.fresh && cached.catalog_state.cache_hit);
    assert_eq!(cached.versions[0].id, new_release);
    let selected = restarted
        .resolve_install(
            authority.operation(),
            new_release,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(selected.id(), new_release);
    assert!(matches!(
        restarted
            .resolve_install(authority.operation(), "absent", &CancellationToken::new())
            .await,
        Err(CatalogError::UnknownVersion)
    ));
}

#[tokio::test]
async fn malformed_refresh_preserves_stale_records_without_poisoning_the_cache() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let authority = ManagedLibraryTestAuthority::open(root.path()).unwrap();
    let bytes = manifest(&[("1.21.11", "release")]);
    axial_minecraft::manifest::cache_version_manifest(authority.operation(), &bytes)
        .await
        .unwrap();
    make_cache_stale(root.path());
    let (catalog, server) = fixture_catalog(b"{ malformed".to_vec());
    let snapshot = catalog
        .snapshot(authority.operation(), &CancellationToken::new())
        .await;
    server.finish();
    assert_eq!(snapshot.catalog_state.state_id, CatalogStateId::Stale);
    assert_eq!(
        snapshot.catalog_state.failure,
        Some(CatalogFailure::Malformed)
    );
    assert!(snapshot.catalog_state.stale && !snapshot.catalog_state.fresh);
    assert_eq!(snapshot.versions[0].id, "1.21.11");
    assert_eq!(
        fs::read(root.path().join("cache/version_manifest_v2.json")).unwrap(),
        bytes
    );
}

#[tokio::test]
async fn valid_empty_catalog_is_distinct_from_malformed_response_and_missing_cache() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let authority = ManagedLibraryTestAuthority::open(root.path()).unwrap();
    let (catalog, server) = fixture_catalog(manifest(&[]));
    let empty = catalog
        .snapshot(authority.operation(), &CancellationToken::new())
        .await;
    server.finish();
    assert_eq!(empty.catalog_state.state_id, CatalogStateId::Empty);
    assert!(empty.catalog_state.empty && empty.catalog_state.fresh);
    make_cache_stale(root.path());
    let (catalog, server) = fixture_catalog(b"{}".to_vec());
    let stale_empty = catalog
        .snapshot(authority.operation(), &CancellationToken::new())
        .await;
    server.finish();
    assert_eq!(stale_empty.catalog_state.state_id, CatalogStateId::Stale);
    assert!(stale_empty.catalog_state.empty);

    let other_root =
        tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let other = ManagedLibraryTestAuthority::open(other_root.path()).unwrap();
    let (catalog, server) = fixture_catalog(b"{}".to_vec());
    let malformed = catalog
        .snapshot(other.operation(), &CancellationToken::new())
        .await;
    server.finish();
    assert_eq!(malformed.catalog_state.state_id, CatalogStateId::Malformed);
    assert!(!malformed.catalog_state.empty);
}

#[tokio::test]
async fn cancelled_request_does_not_publish_a_cache() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let authority = ManagedLibraryTestAuthority::open(root.path()).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let snapshot = Catalog::default()
        .snapshot(authority.operation(), &cancel)
        .await;
    assert_eq!(
        snapshot.catalog_state.failure,
        Some(CatalogFailure::Cancelled)
    );
    assert!(!root.path().join("cache/version_manifest_v2.json").exists());
}
