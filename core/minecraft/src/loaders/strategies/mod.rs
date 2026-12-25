mod common;

use crate::download::DownloadProgress;
use crate::loaders::types::{LoaderError, LoaderInstall, LoaderInstallPlan, LoaderInstallStrategy};
use crate::managed::fs::ManagedLibraryOperation;
use crate::runtime::ManagedRuntimeCache;

/// Installs the Minecraft version and then the loader on it.
pub(super) async fn install_build<F>(
    library_root: &ManagedLibraryOperation,
    runtime_cache: &ManagedRuntimeCache,
    plan: LoaderInstallPlan,
    mut send: F,
    #[cfg(feature = "test-support")] test_endpoints: Option<crate::download::InstallTestEndpoints>,
) -> Result<LoaderInstall, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let base = Box::pin(common::ensure_base_version(
        library_root,
        runtime_cache,
        &plan.record.minecraft_version,
        &mut send,
        #[cfg(feature = "test-support")]
        test_endpoints.as_ref(),
    ))
    .await?;
    let loader = match plan.record.strategy {
        LoaderInstallStrategy::FabricProfile | LoaderInstallStrategy::QuiltProfile => {
            Box::pin(common::install_profile_loader(
                library_root,
                plan,
                &base,
                &mut send,
                #[cfg(feature = "test-support")]
                test_endpoints.as_ref(),
            ))
            .await?
        }
        LoaderInstallStrategy::ForgeModern
        | LoaderInstallStrategy::ForgeLegacyInstaller
        | LoaderInstallStrategy::NeoForgeModern => {
            Box::pin(common::install_installer_loader(
                library_root,
                plan,
                &base,
                &mut send,
            ))
            .await?
        }
        LoaderInstallStrategy::ForgeEarliestLegacy => {
            Box::pin(common::install_legacy_loader(
                library_root,
                plan,
                &base,
                &mut send,
            ))
            .await?
        }
    };
    Ok(LoaderInstall { base, loader })
}
