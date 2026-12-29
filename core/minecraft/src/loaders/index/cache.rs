//! What the loaders offer, kept on disk for the time without a network.

use crate::loaders::types::{
    CachedCatalog, LOADER_CATALOG_SCHEMA_VERSION, LoaderAvailability, LoaderCatalogState,
    LoaderError, catalog_time_ms,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const NOT_KEPT: &str = "Loader catalog is available, but the offline cache could not be updated.";

/// The kept answer if it is new, else that of the server, and the old one if there is none.
pub async fn resolve_cached<T: Serialize + DeserializeOwned>(
    library: &Path,
    name: &str,
    keep_for: Duration,
    live: impl Future<Output = Result<T, LoaderError>>,
) -> Result<(T, LoaderCatalogState), LoaderError> {
    let now = LoaderAvailability {
        fresh: true,
        stale: false,
        cache_hit: false,
        checked_at_ms: catalog_time_ms(),
        last_success_at_ms: None,
        last_error: None,
        last_failure_kind: None,
    };
    let mut kept = read::<T>(library, name);
    if let Some(kept) = kept.take_if(|kept| is_new(kept.fetched_at_ms, keep_for)) {
        let availability = LoaderAvailability {
            cache_hit: true,
            last_success_at_ms: Some(kept.fetched_at_ms),
            ..now
        };
        return Ok((kept.value, LoaderCatalogState { availability }));
    }
    match live.await {
        Ok(value) => {
            let new = CachedCatalog::new(value);
            let is_kept = write(library, name, &new).is_ok();
            let availability = LoaderAvailability {
                last_success_at_ms: Some(new.fetched_at_ms),
                last_error: (!is_kept).then(|| NOT_KEPT.to_owned()),
                ..now
            };
            Ok((new.value, LoaderCatalogState { availability }))
        }
        Err(error) => {
            let Some(failure_kind) = error.availability_failure_kind() else {
                return Err(error);
            };
            let message = failure_kind.as_str().to_owned();
            let Some(kept) = kept else {
                return Err(LoaderError::CatalogUnavailable {
                    message,
                    provider_failure_kind: error.provider_failure_kind(),
                    provider_status: error.provider_status(),
                });
            };
            let availability = LoaderAvailability {
                fresh: false,
                stale: true,
                cache_hit: true,
                last_success_at_ms: Some(kept.fetched_at_ms),
                last_error: Some(message),
                last_failure_kind: Some(failure_kind),
                ..now
            };
            Ok((kept.value, LoaderCatalogState { availability }))
        }
    }
}

fn read<T: DeserializeOwned>(library: &Path, name: &str) -> Option<CachedCatalog<T>> {
    let bytes = std::fs::read(folder(library).join(name)).ok()?;
    let kept = serde_json::from_slice::<CachedCatalog<T>>(&bytes).ok()?;
    (kept.schema_version == LOADER_CATALOG_SCHEMA_VERSION).then_some(kept)
}

pub(super) fn write<T: Serialize>(
    library: &Path,
    name: &str,
    kept: &CachedCatalog<T>,
) -> io::Result<()> {
    let folder = folder(library);
    std::fs::create_dir_all(&folder)?;
    axial_fs::write(&folder.join(name), &serde_json::to_vec(kept)?)
}

fn folder(library: &Path) -> PathBuf {
    library.join("cache/loaders/catalog")
}

/// A date in the future is not new, because it never gets old.
fn is_new(fetched_at_ms: i64, keep_for: Duration) -> bool {
    let age = u128::try_from(catalog_time_ms() - fetched_at_ms);
    fetched_at_ms >= 0 && age.is_ok_and(|age| age < keep_for.as_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loaders::types::LoaderProviderFailureKind;

    const NAME: &str = "catalog.json";
    const MINUTE: Duration = Duration::from_secs(60);

    fn kept_at(fetched_at_ms: i64, schema_version: u32) -> CachedCatalog<String> {
        CachedCatalog {
            schema_version,
            fetched_at_ms,
            value: "kept".into(),
        }
    }

    async fn ask(
        library: &Path,
        answer: Result<&str, LoaderError>,
    ) -> Result<(String, LoaderAvailability), LoaderError> {
        let live = std::future::ready(answer.map(str::to_owned));
        let (value, state) = resolve_cached(library, NAME, MINUTE, live).await?;
        Ok((value, state.availability))
    }

    fn no_answer() -> Result<&'static str, LoaderError> {
        Err(LoaderError::ProviderUnavailable {
            kind: LoaderProviderFailureKind::HttpServer,
            status: Some(503),
        })
    }

    #[tokio::test]
    async fn the_server_is_asked_once_the_kept_answer_is_old() {
        let library = tempfile::tempdir().unwrap();
        let (value, state) = ask(library.path(), Ok("first")).await.unwrap();
        assert!(value == "first" && state.fresh && !state.cache_hit);
        let (value, state) = ask(library.path(), Ok("second")).await.unwrap();
        assert!(value == "first" && state.fresh && state.cache_hit);

        let now = catalog_time_ms();
        for (date, schema) in [
            (now - 60_000, LOADER_CATALOG_SCHEMA_VERSION),
            (now + 60_000, LOADER_CATALOG_SCHEMA_VERSION),
            (now, LOADER_CATALOG_SCHEMA_VERSION - 1),
        ] {
            write(library.path(), NAME, &kept_at(date, schema)).unwrap();
            let (value, state) = ask(library.path(), Ok("new")).await.unwrap();
            assert!(value == "new" && !state.cache_hit);
        }
    }

    #[tokio::test]
    async fn without_an_answer_the_old_one_is_used() {
        let library = tempfile::tempdir().unwrap();
        assert!(matches!(
            ask(library.path(), no_answer()).await,
            Err(LoaderError::CatalogUnavailable {
                provider_status: Some(503),
                ..
            })
        ));
        let old = kept_at(1, LOADER_CATALOG_SCHEMA_VERSION);
        write(library.path(), NAME, &old).unwrap();
        let (value, state) = ask(library.path(), no_answer()).await.unwrap();
        assert!(value == "kept" && state.stale && state.last_success_at_ms == Some(1));
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_kept_still_counts() {
        let library = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder(library.path()).join(NAME)).unwrap();
        let (value, state) = ask(library.path(), Ok("live")).await.unwrap();
        assert!(value == "live" && state.fresh);
        assert_eq!(state.last_error.as_deref(), Some(NOT_KEPT));
    }
}
