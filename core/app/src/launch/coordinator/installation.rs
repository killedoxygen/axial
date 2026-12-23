//! The files, the Java and the natives of one accepted launch. Every branch is
//! joined before any result is used, so a failure abandons no accepted work.

use super::*;
use crate::{
    composition::CompositionSettled,
    install::{
        artifacts::InstalledVersionReceipt,
        vanilla::{NativeUse, PreparedNatives},
    },
    launch::{libraries, reports::StageTimings},
    runtime::discovery::SelectedRuntime,
};
use axial_minecraft::managed_path::ManagedLibraryOperation;
use std::path::{Path, PathBuf};

/// What one accepted launch prepares with.
pub(super) struct Preparing<'a> {
    pub(super) admitted: &'a RegisteredInstance,
    pub(super) settings: &'a EffectiveLaunchSettings,
    pub(super) options: &'a LaunchOptions,
    pub(super) library: &'a ManagedLibraryOperation,
    pub(super) library_dir: &'a Path,
    pub(super) game_dir: &'a Path,
    pub(super) stages: &'a StageTimings,
    pub(super) cancellation: &'a CancellationToken,
    /// Keeps the natives until the launch settles them, also after a refusal.
    pub(super) natives: &'a Mutex<Option<Arc<PreparedNatives>>>,
    pub(super) libraries: Arc<libraries::Retention>,
}

pub(super) struct Installation {
    pub(super) composition: CompositionSettled,
    pub(super) installed: InstalledVersionReceipt,
    pub(super) installed_versions: crate::catalog::InstalledSnapshot,
    pub(super) java: Java,
    pub(super) game_libraries: Option<libraries::Prepared>,
    pub(super) game_assets: Option<PathBuf>,
}

/// The Java and what only fits to it.
pub(super) struct Java {
    pub(super) runtime: SelectedRuntime,
    pub(super) launcher_args: Vec<String>,
    pub(super) natives: Option<Arc<PreparedNatives>>,
    pub(super) mods: Option<ModSet>,
    /// Set when the runtime is newer than the one that the release names.
    pub(super) newer: Option<NewerJava>,
    pub(super) offer: Offer,
}

impl LaunchCoordinator {
    pub(super) async fn installation(
        &self,
        launch: Preparing<'_>,
    ) -> Result<Installation, LaunchError> {
        let Preparing {
            admitted,
            stages,
            cancellation,
            ..
        } = launch;
        let instance = &admitted.record().instance;
        // Only the verified version names its runtime. Until it does, verify the
        // installed one that this release usually needs beside the installation check.
        let early = async {
            if !launch.settings.java_path.trim().is_empty() {
                return None;
            }
            let java = axial_minecraft::launch::expected_java(&instance.minecraft_version);
            let found = stages
                .time("java_early", "Find installed Java", async {
                    Ok::<_, std::convert::Infallible>(
                        self.runtime_discovery(launch.settings, &java)
                            .find_installed(&java, cancellation)
                            .await,
                    )
                })
                .await
                .ok()??;
            Some((java, found))
        };
        let installed = async {
            let (installed, installed_versions) = stages
                .time("installation", "Installed game files", async {
                    let (installed, installed_versions) = tokio::join!(
                        self.installs
                            .ready_version(admitted.generation(), &instance.version_id),
                        crate::catalog::installed_snapshot(admitted.generation()),
                    );
                    let installed = installed.map_err(install_read_error)?;
                    let installed_versions =
                        installed_versions.map_err(|_| LaunchError::LibraryUnavailable)?;
                    if !installed_versions.admits_target(&instance.version_id) {
                        return Err(LaunchError::InstalledVersionsDegraded);
                    }
                    Ok((installed, installed_versions))
                })
                .await?;
            let (installed, game_libraries) = stages
                .time("game_libraries", "Game library inputs", async {
                    installed
                        .prepare_game_libraries(None)
                        .await
                        .map_err(game_libraries_error)
                })
                .await?;
            Ok::<_, LaunchError>((installed, installed_versions, game_libraries))
        };
        // The search for Java only runs while every worker is free, so it goes first.
        let (early, installed) = tokio::join!(early, installed);
        let (installed, installed_versions, game_libraries) = installed?;
        let (composition, files, java) = tokio::join!(
            stages.time("composition", "Managed files", async {
                self.compositions
                    .settled_for_launch(admitted)
                    .await
                    .map_err(composition_error)
            }),
            stages.time("game_files", "Game libraries and assets", async {
                let game_libraries = match game_libraries {
                    Some(inputs) => Some(
                        libraries::prepare(
                            inputs,
                            launch.library,
                            launch.libraries.clone(),
                            cancellation,
                        )
                        .await?,
                    ),
                    None => None,
                };
                let game_assets = crate::launch::assets::prepare(
                    &installed,
                    launch.library,
                    launch.library_dir,
                    launch.game_dir,
                    launch.libraries.clone(),
                    cancellation,
                )
                .await?;
                Ok::<_, LaunchError>((game_libraries, game_assets))
            }),
            self.java(&launch, &installed, early),
        );
        let composition = composition?;
        let java = java?;
        let (game_libraries, game_assets) = files?;
        Ok(Installation {
            composition,
            installed,
            installed_versions,
            java,
            game_libraries,
            game_assets,
        })
    }

    async fn java(
        &self,
        launch: &Preparing<'_>,
        installed: &InstalledVersionReceipt,
        early: Option<(axial_minecraft::JavaVersion, SelectedRuntime)>,
    ) -> Result<Java, LaunchError> {
        let Preparing {
            admitted,
            settings,
            options,
            stages,
            cancellation,
            ..
        } = *launch;
        let instance = &admitted.record().instance;
        let required = installed.version().java_for(&instance.minecraft_version);
        let optimizes = optimizes(settings, options);
        let mods = match optimizes {
            true => ModSet::of(instance, admitted.game_directory()).await,
            false => None,
        };
        // The mods decide which Java runs them.
        let newer = match optimizes {
            true => self
                .newer_java(options, instance, installed, mods.as_ref(), cancellation)
                .await
                .filter(NewerJava::runs),
            false => None,
        };
        let runtime = stages.time("runtime", "Java runtime", async {
            // Provisioning holds the entire download pipeline across yields.
            // Keep it off the nested launch and installation join frames.
            let discovery = self.runtime_discovery(settings, &required);
            let newer = newer.as_ref().map(|newer| newer.runtime.clone());
            let runtime = stages
                .time(
                    "java_discovery",
                    "Select and verify Java",
                    Box::pin(async {
                        match newer.or_else(|| adopt(early, &required)) {
                            Some(_) if cancellation.is_cancelled() => {
                                Err(JavaDiscoveryError::Cancelled)
                            }
                            Some(found) => Ok(found),
                            None => {
                                discovery
                                    .prepare_for_launch(
                                        &required,
                                        &settings.java_path,
                                        cancellation,
                                    )
                                    .await
                            }
                        }
                    }),
                )
                .await
                .map_err(LaunchError::RuntimeFailure)?;
            let launcher_args = crate::launch::jvm::proven_launcher_args(
                options.performance_mode,
                &options.jvm_preset,
                &runtime.probe,
                runtime.managed.is_some(),
                cancellation.cancelled(),
            )
            .await;
            if cancellation.is_cancelled() {
                return Err(LaunchError::Cancelled);
            }
            let launcher_args = launcher_args.map_err(|error| {
                tracing::warn!(?error, stage = "launcher_args", "Launch plan rejected.");
                LaunchError::PlanRejected
            })?;
            Ok::<_, LaunchError>((runtime, launcher_args))
        });
        let environment = crate::launch::plan::environment(options.resolution.is_some());
        let natives = async {
            let offer = stages
                .time("runtime_selection", "Runtime selection", async {
                    let (true, Some(storage)) = (optimizes, &self.intents.storage) else {
                        return Ok(Offer::default());
                    };
                    let offer = Offer::lookup(
                        storage,
                        instance,
                        mods.clone(),
                        installed,
                        launch.library_dir,
                        &environment,
                        launch.library,
                    );
                    Ok::<_, LaunchError>(offer.await.unwrap_or_default())
                })
                .await?;
            let natives = stages
                .time("natives", "Native libraries", async {
                    let natives = installed
                        .prepare_natives(
                            launch.library,
                            launch.library_dir,
                            &environment,
                            Some(self.installs.natives()),
                            if offer.ready.is_some() {
                                NativeUse::Optimized
                            } else {
                                NativeUse::Launch
                            },
                        )
                        .await
                        .map_err(|_| LaunchError::InstallUnavailable)?
                        .map(Arc::new);
                    // Retained before any sibling result is read: every
                    // later refusal settles this exact directory.
                    *launch
                        .natives
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = natives.clone();
                    Ok::<_, LaunchError>(natives)
                })
                .await?;
            Ok::<_, LaunchError>((natives, offer))
        };
        let (runtime, natives) = tokio::join!(runtime, natives);
        let ((runtime, launcher_args), (natives, offer)) = (runtime?, natives?);
        Ok(Java {
            runtime,
            launcher_args,
            natives,
            mods,
            newer,
            offer,
        })
    }
}

/// A runtime found before the version was verified serves only the requirement that the version names.
pub(super) fn adopt<T>(
    found: Option<(axial_minecraft::JavaVersion, T)>,
    required: &axial_minecraft::JavaVersion,
) -> Option<T> {
    found
        .filter(|(expected, _)| expected == required)
        .map(|(_, runtime)| runtime)
}
