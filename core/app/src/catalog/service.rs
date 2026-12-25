//! Catalog reads as owned tasks holding a managed-library pin.

use super::{Catalog, CatalogError, VersionsResponse, installed_versions};
use crate::{library::LibraryLifecycle, tasks::TaskOwner};
use std::sync::Arc;

#[derive(Clone)]
pub struct CatalogService {
    library: LibraryLifecycle,
    catalog: Arc<Catalog>,
    tasks: TaskOwner,
}

impl CatalogService {
    pub fn new(library: LibraryLifecycle, catalog: Arc<Catalog>, tasks: TaskOwner) -> Self {
        Self {
            library,
            catalog,
            tasks,
        }
    }

    pub async fn installed(&self) -> Result<VersionsResponse, CatalogError> {
        let unavailable = CatalogError::InstalledUnavailable;
        let Ok(pin) = self.library.admit() else {
            return Err(unavailable);
        };
        let Ok(operation) = pin.managed_library() else {
            return Err(unavailable);
        };
        let catalog = self.catalog.clone();
        let Ok(read) = self
            .tasks
            .try_spawn((pin, operation.clone()), move |_| async move {
                let snapshot = catalog.cached_snapshot(&operation).await;
                installed_versions(&operation, Some(&snapshot)).await
            })
        else {
            return Err(unavailable);
        };
        read.join().await.unwrap_or(Err(unavailable))
    }
}
