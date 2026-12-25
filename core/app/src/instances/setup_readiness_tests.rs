use super::*;
use crate::{
    accounts::{
        credential_store::CredentialStore, directory::AccountDirectory, session::AuthService,
    },
    launch::{
        coordinator::{LaunchCoordinator, LaunchError},
        session::SessionManager,
    },
    network::{ClientConfig, ProviderClient},
    runtime::discovery::RuntimeDiscovery,
    skins::{ProfileMedia, library::SavedSkinLibrary, store::SavedSkinStore},
};

pub(super) struct LoaderCatalogFixture {
    pub builds: Vec<LoaderBuildRecord>,
    pub versions: Vec<axial_minecraft::LoaderGameVersion>,
    pub state: loaders::LoaderCatalogState,
}

pub(crate) fn fixture() -> (tempfile::TempDir, SetupService, Arc<AccountDirectory>) {
    let root = tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
        .unwrap();
    let (service, accounts) = open_fixture(root.path(), crate::library::LibraryId::new());
    service
        .settings
        .update(
            serde_json::from_value(serde_json::json!({
                "performance_mode": "vanilla",
                "java_path_override": root.path().join("no-java-here").to_str().unwrap(),
            }))
            .unwrap(),
        )
        .unwrap();
    seed_catalog(&service);
    (root, service, accounts)
}

/// Setup, instances and their task owner with "1.21.4" already installed, for
/// features that build on setup.
pub(crate) async fn ready_fixture() -> (tempfile::TempDir, Arc<SetupService>, Arc<InstanceService>)
{
    let (root, service, _) = fixture();
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    let instances = service.instances.clone();
    (root, Arc::new(service), instances)
}

fn open_fixture(
    root: &std::path::Path,
    library_id: crate::library::LibraryId,
) -> (SetupService, Arc<AccountDirectory>) {
    let library = match crate::library::LibraryLifecycle::open_with_id(root, library_id) {
        crate::library::LibraryOpenOutcome::Ready(library) => library,
        other => panic!("isolated test library did not open: {other:?}"),
    };
    compose_fixture(root, library)
}

fn compose_fixture(
    root: &std::path::Path,
    library: crate::library::LibraryLifecycle,
) -> (SetupService, Arc<AccountDirectory>) {
    let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
    storage.migrate(crate::storage::SCHEMA).unwrap();
    let instances = Arc::new(InstanceService::new(
        super::super::directory::InstanceDirectories::new(
            super::super::directory::Registry::new(storage.clone()),
            library,
            crate::tasks::Exclusions::new(),
        ),
        crate::tasks::TaskOwner::new(16).unwrap(),
    ));
    let tasks = instances.tasks.clone();
    let directories = instances.directories().clone();
    let library = directories.library();
    let runtime = axial_minecraft::ManagedRuntimeCache::isolated_for_test().unwrap();
    let queue = Arc::new(
        InstallQueue::new(
            storage.clone(),
            library.clone(),
            directories.exclusions().clone(),
            tasks.clone(),
            runtime.clone(),
        )
        .unwrap()
        .with_physical_work(crate::install::artifacts::tests::fixture_physical_work()),
    );
    let client = ProviderClient::new(ClientConfig::default()).unwrap();
    let settings = Arc::new(SettingsStore::new(storage.clone()).unwrap());
    let accounts = Arc::new(AccountDirectory::new(storage.clone()).unwrap());
    let auth = Arc::new(AuthService::new(
        accounts.clone(),
        Arc::new(CredentialStore::isolated_for_tests()),
        tasks.clone(),
    ));
    let root_pin = library.admit().unwrap();
    let skins = ProfileMedia::new(
        Arc::new(SavedSkinLibrary::new(
            SavedSkinStore::new(storage.clone()),
            root_pin.clone(),
        )),
        accounts.clone(),
        auth.clone(),
        tasks.clone(),
        root_pin,
    )
    .unwrap();
    let launch = Arc::new(LaunchCoordinator::new(
        directories,
        accounts.clone(),
        settings.clone(),
        queue.as_ref().clone(),
        RuntimeDiscovery::new(runtime, tasks.clone())
            .with_probe_timeout_for_test(std::time::Duration::from_secs(60)),
        auth,
        skins,
        SessionManager::new(tasks.clone(), storage).unwrap(),
        tasks,
    ));
    let service = SetupService::new(
        instances,
        Arc::new(Catalog::new(client)),
        queue,
        settings,
        launch,
    );
    (service, accounts)
}

fn seed_catalog(service: &SetupService) {
    let pin = service.instances.directories().library().admit().unwrap();
    let operation = pin.managed_library().unwrap();
    let versions = ["1.21.4", "1.20.1"]
        .into_iter()
        .map(|id| {
            serde_json::json!({
                "id":id, "type":"release", "url":format!("https://piston-meta.mojang.com/{id}.json"),
                "sha1":"a".repeat(40), "time":"2024-12-03T00:00:00Z", "releaseTime":"2024-12-03T00:00:00Z"
            })
        })
        .collect::<Vec<_>>();
    let manifest = serde_json::json!({
        "latest": {"release":"1.21.4", "snapshot":"1.21.4"},
        "versions": versions
    });
    axial_minecraft::manifest::persist_version_manifest_cache_fixture_for_test(
        &operation,
        &serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

#[cfg(unix)]
fn use_probe_java(
    root: &std::path::Path,
    service: &SetupService,
    prelude: &str,
) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let java = root.join("java");
    std::fs::write(
        &java,
        format!(
            "#!/bin/sh\n{prelude}printf 'java.version = 21.0.3\\nos.arch = {}\\njava.vendor = Eclipse Adoptium\\n' >&2\n",
            std::env::consts::ARCH,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    service
        .settings
        .update(
            serde_json::from_value(serde_json::json!({
                "java_path_override": java.to_str().unwrap(),
            }))
            .unwrap(),
        )
        .unwrap();
    java
}

fn select_unowned_microsoft_account(accounts: &AccountDirectory) {
    use crate::accounts::{microsoft::MinecraftProfile, model::MicrosoftIdentity};

    let profile = uuid::Uuid::new_v4().simple().to_string();
    accounts
        .commit_microsoft(
            accounts.selection_revision().unwrap(),
            MicrosoftIdentity {
                login_id: uuid::Uuid::new_v4().to_string(),
                profile_id: profile.clone(),
                display_name: "UnownedPlayer".into(),
                credential_revision: 1,
                profile: MinecraftProfile {
                    id: profile,
                    name: "UnownedPlayer".into(),
                    skins: vec![],
                    capes: vec![],
                },
                owns_minecraft_java: false,
            },
        )
        .unwrap();
}

const FABRIC_BUILDS: &[u8] = br#"[{"loader":{"version":"0.16.14","stable":true,"maven":"net.fabricmc:fabric-loader:0.16.14"},"intermediary":{"version":"1.21.4","maven":"net.fabricmc:intermediary:1.21.4"},"launcherMeta":{"mainClass":{"client":"net.fabricmc.loader.impl.launch.knot.KnotClient"}}}]"#;

fn profile_build(
    component: LoaderComponentId,
    minecraft: &str,
    loader: &str,
    reason: LoaderSelectionReason,
) -> LoaderBuildRecord {
    let (strategy, base) = match component {
        LoaderComponentId::Fabric => ("fabric_profile", "https://meta.fabricmc.net/v2/versions"),
        LoaderComponentId::Quilt => ("quilt_profile", "https://meta.quiltmc.org/v3/versions"),
        _ => panic!("profile fixture requires Fabric or Quilt"),
    };
    serde_json::from_value(serde_json::json!({
        "component_id":component, "component_name":component.display_name(),
        "build_id":loaders::build_id_for(component, minecraft, loader),
        "minecraft_version":minecraft, "loader_version":loader,
        "version_id":loaders::installed_version_id_for(component, minecraft, loader).unwrap(),
        "build_meta":{"selection":{"reason":reason}},
        "strategy":strategy, "artifact_kind":"profile_json", "installability":"installable",
        "install_source":{"kind":"profile_json", "url":format!("{base}/loader/{minecraft}/{loader}/profile/json")}
    }))
    .unwrap()
}

fn stale_loader_catalog() -> LoaderCatalogFixture {
    LoaderCatalogFixture {
        builds: vec![profile_build(
            LoaderComponentId::Fabric,
            "1.21.4",
            "0.16.14",
            LoaderSelectionReason::Stable,
        )],
        versions: vec![serde_json::from_value(serde_json::json!({"id":"1.21.4"})).unwrap()],
        state: loaders::LoaderCatalogState {
            availability: loaders::LoaderAvailability {
                fresh: false,
                stale: true,
                cache_hit: true,
                ..Default::default()
            },
        },
    }
}

#[tokio::test]
async fn loader_picker_retains_beta_labels_without_treating_unknown_as_an_unstable_default() {
    let (_root, mut service, _) = fixture();
    let cases = [
        (LoaderSelectionReason::Recommended, false),
        (LoaderSelectionReason::LatestStable, false),
        (LoaderSelectionReason::Stable, false),
        (LoaderSelectionReason::Unlabeled, false),
        (LoaderSelectionReason::Latest, true),
        (LoaderSelectionReason::LatestUnstable, true),
        (LoaderSelectionReason::Unstable, true),
        (LoaderSelectionReason::Unknown, false),
    ];
    let mut catalog = stale_loader_catalog();
    catalog.state.availability.fresh = true;
    catalog.state.availability.stale = false;
    catalog.builds = cases
        .iter()
        .enumerate()
        .map(|(index, (reason, _))| {
            profile_build(
                LoaderComponentId::Fabric,
                "1.21.4",
                &format!("0.16.{}", index + 14),
                *reason,
            )
        })
        .collect();
    let unknown = catalog.builds.last().unwrap().clone();
    service.loader_catalog_fixture = Some(catalog);
    let mut service = Arc::new(service);
    let view = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(view.auto.enabled);
    for (index, (option, (_, beta))) in view.builds.iter().zip(cases).enumerate() {
        assert_eq!(option.channel_id, if beta { "beta" } else { "stable" });
        assert_eq!(option.channel_label, if beta { "Beta" } else { "Stable" });
        assert_eq!(option.recommended, index == 0);
        assert!(option.enabled);
    }
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .builds = vec![unknown];
    let unknown_only = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(!unknown_only.auto.enabled);
    assert!(!unknown_only.builds[0].recommended);
    assert_eq!(unknown_only.builds[0].channel_id, "stable");
    assert!(unknown_only.builds[0].enabled);
}

#[tokio::test]
async fn incompatible_quilt_build_is_disabled_and_rejected_even_when_installed() {
    let (_root, mut service, _) = fixture();
    let component = LoaderComponentId::Quilt;
    let minecraft = "26.1.2";
    let incompatible = profile_build(
        component,
        minecraft,
        "0.29.2",
        LoaderSelectionReason::Unlabeled,
    );
    let compatible = profile_build(
        component,
        minecraft,
        "0.30.0-beta.8",
        LoaderSelectionReason::Unstable,
    );
    let mut catalog = stale_loader_catalog();
    catalog.builds = vec![incompatible.clone(), compatible.clone()];
    catalog.state.availability.fresh = true;
    catalog.state.availability.stale = false;
    service.loader_catalog_fixture = Some(catalog);
    for version in [minecraft, &incompatible.version_id, &compatible.version_id] {
        crate::install::queue::tests::install_ready_fixture(&service.installs, version).await;
    }
    let pin = service.instances.directories().library().admit().unwrap();
    assert!(
        service
            .installs
            .ready_version(&pin, &incompatible.version_id)
            .await
            .is_ok(),
        "the compatibility gate must not rely on missing or damaged artifacts"
    );
    let mut service = Arc::new(service);
    for fresh in [true, false] {
        let availability = &mut Arc::get_mut(&mut service)
            .unwrap()
            .loader_catalog_fixture
            .as_mut()
            .unwrap()
            .state
            .availability;
        availability.fresh = fresh;
        availability.stale = !fresh;
        let view = service
            .loader_builds(component.as_str(), minecraft)
            .await
            .unwrap();
        assert!(view.auto.enabled);
        assert!(view.builds[0].installed && !view.builds[0].enabled);
        assert!(!view.builds[0].recommended);
        assert_eq!(
            view.builds[0].disabled_reason.as_deref(),
            Some("This Quilt build is known to be incompatible with Minecraft 26.1.2.")
        );
        assert!(view.builds[1].installed && view.builds[1].enabled && view.builds[1].recommended);
        assert_eq!(view.builds[1].channel_label, "Beta");
    }
    let automatic = format!("loader_auto|{}|{minecraft}", component.as_str());
    assert_eq!(
        service.resolve(&automatic).await.unwrap().0.version_id(),
        compatible.version_id
    );
    let exact_compatible = format!(
        "loader_build|{}|{}",
        component.as_str(),
        compatible.build_id
    );
    assert_eq!(
        service
            .resolve(&exact_compatible)
            .await
            .unwrap()
            .0
            .version_id(),
        compatible.version_id
    );
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .builds = vec![incompatible.clone()];
    let unavailable = service
        .loader_builds(component.as_str(), minecraft)
        .await
        .unwrap();
    assert!(!unavailable.auto.enabled && !unavailable.builds[0].enabled);
    assert!(matches!(
        service.resolve(&automatic).await,
        Err(InstanceError::VersionUnavailable)
    ));
    let before = service.installs.snapshot();
    let result = service
        .create(CreateInstanceRequest {
            name: "Incompatible installed Quilt".into(),
            selection_id: format!(
                "loader_build|{}|{}",
                component.as_str(),
                incompatible.build_id
            ),
            ..Default::default()
        })
        .await;
    assert!(matches!(result, Err(InstanceError::VersionUnavailable)));
    assert!(service.instances.registry().list().unwrap().is_empty());
    assert_eq!(service.installs.snapshot(), before);
}

#[tokio::test]
async fn loader_picker_refuses_a_degraded_library_and_recovers_after_restoration() {
    use futures_util::FutureExt;

    let (root, mut service, _) = fixture();
    let catalog = stale_loader_catalog();
    let build = catalog.builds[0].clone();
    service.loader_catalog_fixture = Some(catalog);
    let service = Arc::new(service);
    let journey = std::panic::AssertUnwindSafe(async {
        crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
        crate::install::queue::tests::install_ready_fixture(&service.installs, &build.version_id)
            .await;
        let pin = service.instances.directories().library().admit().unwrap();
        let receipt = service
            .installs
            .ready_version(&pin, &build.version_id)
            .await
            .unwrap();
        let library = pin.read_projection().unwrap();
        let protected: Vec<_> = ["1.21.4", build.version_id.as_str()]
            .into_iter()
            .flat_map(|id| {
                let library = &library;
                ["json", "jar"].map(move |extension| {
                    let path = library.join(format!("versions/{id}/{id}.{extension}"));
                    let bytes = std::fs::read(&path).unwrap();
                    (path, bytes)
                })
            })
            .collect();
        let healthy = service
            .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
            .await
            .unwrap();
        let queue_before = service.installs.snapshot();
        let instances_before = service.instances.registry().list().unwrap();
        let pending_before = serde_json::to_value(service.instances.pending().unwrap()).unwrap();
        let external = library.join("versions/external-degraded-entry");
        assert!(
            std::fs::symlink_metadata(&external)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        );
        std::fs::create_dir(&external).unwrap();
        let metadata = external.join("external-degraded-entry.json");
        let malformed = b"{not valid external version metadata\n";
        std::fs::write(&metadata, malformed).unwrap();
        let degraded = service
            .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
            .await
            .err();
        let preserved = std::fs::read(&metadata).unwrap();
        let queue_after = service.installs.snapshot();
        let instances_after = service.instances.registry().list().unwrap();
        let pending_after = serde_json::to_value(service.instances.pending().unwrap()).unwrap();
        crate::install::artifacts::tests::admitted(|workers| receipt.revalidate(workers)).unwrap();
        std::fs::remove_file(&metadata).unwrap();
        std::fs::remove_dir(&external).unwrap();
        let restored = service
            .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
            .await
            .unwrap();
        drop(receipt);
        drop(pin);
        move || {
            assert_eq!(preserved, malformed);
            assert!(
                std::fs::symlink_metadata(external)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            );
            for (path, bytes) in protected {
                assert_eq!(std::fs::read(path).unwrap(), bytes);
            }
            assert_eq!(queue_after, queue_before);
            assert_eq!(instances_after, instances_before);
            assert_eq!(pending_after, pending_before);
            for view in [&healthy, &restored] {
                assert!(view.auto.enabled);
                assert_eq!(view.builds.len(), 1);
                assert_eq!(view.builds[0].build_id, build.build_id);
                assert!(view.builds[0].installed && view.builds[0].enabled);
            }
            assert!(
                matches!(degraded, Some(InstanceError::InstalledVersionsDegraded)),
                "{degraded:?}"
            );
        }
    })
    .catch_unwind()
    .await;
    let shutdown = std::panic::AssertUnwindSafe(
        service
            .instances
            .tasks
            .shutdown(std::time::Duration::from_secs(5)),
    )
    .catch_unwind()
    .await;
    let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match shutdown {
            Ok(result) => assert!(result.is_ok(), "{result:?}"),
            Err(panic) => std::panic::resume_unwind(panic),
        }
        assert!(service.instances.tasks.status().is_idle());
        match journey {
            Ok(verify) => verify(),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }));
    if let Err(panic) = verification {
        eprintln!("Retained loader picker fixture: {}", root.keep().display());
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn instance_enrichment_leaves_resource_counts_to_detailed_reads_even_during_launch() {
    let (_root, service, _) = fixture();
    let instance = super::super::create::tests::create(&service.instances, "Resource counts").await;
    let game = super::super::create::tests::payload_path(&service.instances, &instance.id);
    std::fs::write(game.join("mods/active.jar"), b"mod").unwrap();
    std::fs::write(game.join("mods/inactive.jar.disabled"), b"disabled mod").unwrap();
    std::fs::create_dir(game.join("saves/World")).unwrap();
    std::fs::write(game.join("resourcepacks/pack.zip"), b"resources").unwrap();
    std::fs::write(game.join("shaderpacks/pack.zip"), b"shaders").unwrap();
    for during_launch in [false, true] {
        let launch =
            during_launch.then(|| service.instances.directories().admit(&instance.id).unwrap());
        let enriched = service.enrich(instance.clone(), &[]).await;
        assert_eq!(
            [
                enriched.saves_count,
                enriched.mods_count,
                enriched.resource_count,
                enriched.shader_count,
            ],
            [0; 4]
        );
        assert!(!enriched.counts_available);
        let read = service
            .instances
            .directories()
            .admit_read(&instance.id)
            .unwrap();
        let mods = crate::resources::mods::list_mods(read.game_directory()).unwrap();
        read.validate_current().unwrap();
        assert_eq!(mods.len(), 2);
        assert_eq!(mods.iter().filter(|entry| entry.enabled).count(), 1);
        drop(launch);
    }
}

#[tokio::test]
async fn automatic_resolution_keeps_the_freshly_selected_provider_build() {
    use crate::testing::{Reply, Server};
    use futures_util::FutureExt;
    use std::time::Duration;

    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let (mut service, _) = open_fixture(root.path(), crate::library::LibraryId::new());
    let library = service.instances.directories().library().clone();
    let owner = service.instances.tasks.clone();
    let registry_revision = service.installs.snapshot().registry_revision;
    // The provider build is fetched once; both later install resolutions fail.
    let server = Server::start(vec![
        Reply::ok(FABRIC_BUILDS),
        Reply::status(404, ""),
        Reply::status(404, ""),
    ]);
    let base = server.origin.clone();
    service.loader_build_url = Some(format!("{base}/v2/versions/loader/1.21.4").parse().unwrap());
    service.installs = Arc::new(
        (*service.installs)
            .clone()
            .with_loader_url(format!("{base}/unavailable-resolution").parse().unwrap()),
    );
    let service = Arc::new(service);
    let mut caller = None;
    let absent = |path: &std::path::Path| {
        std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    let cache = root
        .path()
        .join("cache/loaders/catalog/component-fabric-builds-1.21.4.json");
    let canary = root.path().join("unrelated-user-file.txt");
    let version_id =
        axial_minecraft::installed_version_id_for(LoaderComponentId::Fabric, "1.21.4", "0.16.14")
            .unwrap();
    let journey = std::panic::AssertUnwindSafe(async {
        let pin = library.admit().unwrap();
        let original_library = pin.library_id();
        let operation = pin.managed_library().unwrap();
        operation.prepare_layout().unwrap();
        let initially_absent = absent(&cache)
            && absent(&root.path().join("versions").join(&version_id))
            && loaders::fetch_cached_builds(&operation, LoaderComponentId::Fabric, "1.21.4")
                .unwrap()
                .is_none();
        let not_ready = matches!(
            service.installs.ready_version(&pin, &version_id).await,
            Err(crate::install::queue::InstallError::NotReady)
        );
        drop(operation);
        drop(pin);
        std::fs::write(&canary, b"preserve unrelated user bytes\n").unwrap();
        let instances_before = service.instances.registry().list().unwrap();
        let pending_before = serde_json::to_value(service.instances.pending().unwrap()).unwrap();
        let queue_before = service.installs.snapshot();
        caller = Some(tokio::spawn({
            let service = service.clone();
            async move {
                service
                    .resolve("loader_auto|net.fabricmc.fabric-loader|1.21.4")
                    .await
            }
        }));
        let joined = tokio::time::timeout(Duration::from_secs(5), caller.as_mut().unwrap())
            .await
            .expect("automatic resolution did not settle");
        drop(caller.take());
        let resolved = joined.unwrap().map(|(target, request, admission)| {
            let original = admission.generation().library_id() == original_library;
            let valid = admission.validate().is_ok();
            (target, request, original, valid)
        });
        let cached_bytes = std::fs::read(&cache).unwrap();
        let explicit = tokio::time::timeout(
            Duration::from_secs(5),
            service.resolve(&format!(
                "loader_build|net.fabricmc.fabric-loader|{}",
                loaders::build_id_for(LoaderComponentId::Fabric, "1.21.4", "0.16.14")
            )),
        )
        .await
        .expect("explicit resolution did not settle")
        .map(|_| ());
        let created = if resolved.is_ok() {
            Some(
                tokio::time::timeout(
                    Duration::from_secs(5),
                    service.create(
                        serde_json::from_value(serde_json::json!({
                            "name": "ProviderRefusal",
                            "selection_id": "loader_auto|net.fabricmc.fabric-loader|1.21.4"
                        }))
                        .unwrap(),
                    ),
                )
                .await
                .expect("creation did not settle")
                .map(|created| serde_json::to_value(created).unwrap()),
            )
        } else {
            None
        };
        let records_after = service.instances.registry().list().unwrap();
        let registered = records_after.first().is_some_and(|record| {
            service
                .instances
                .directories()
                .admit(&record.instance.id)
                .is_ok_and(|admitted| admitted.revalidate().is_ok())
        });
        let queue_after = service.installs.snapshot();
        move || {
            assert!(
                initially_absent && not_ready,
                "fixture must require a real provider build, not a Ready target"
            );
            assert!(instances_before.is_empty());
            assert_eq!(pending_before, serde_json::json!([]));
            assert_eq!(queue_after, queue_before);
            (
                resolved,
                explicit,
                created,
                records_after,
                registered,
                cached_bytes,
            )
        }
    })
    .catch_unwind()
    .await;
    service.installs.close_admission();
    let shutdown = std::panic::AssertUnwindSafe(owner.shutdown(Duration::from_secs(15)))
        .catch_unwind()
        .await;
    let remaining = match caller.take() {
        Some(mut caller) => {
            caller.abort();
            Some(
                tokio::time::timeout(Duration::from_secs(1), &mut caller)
                    .await
                    .is_ok_and(|joined| match joined {
                        Ok(_) => true,
                        Err(error) => error.is_cancelled(),
                    }),
            )
        }
        None => None,
    };
    let observers =
        tokio::time::timeout(Duration::from_secs(5), service.installs.join_observers()).await;
    let server = tokio::task::spawn_blocking(move || server.finish());
    let server = tokio::time::timeout(Duration::from_secs(18), server).await;
    let final_state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let pin = library.admit().unwrap();
        let operation = pin.managed_library().unwrap();
        (
            service.instances.registry().list().unwrap(),
            service.instances.pending().unwrap(),
            service.installs.snapshot(),
            loaders::fetch_cached_builds(&operation, LoaderComponentId::Fabric, "1.21.4").unwrap(),
        )
    }));
    let receipt = owner.shutdown_receipt();
    let receipted = receipt
        .as_ref()
        .is_some_and(|receipt| receipt.belongs_to(&owner));
    let idle = owner.status().is_idle();
    let unsettled = service.installs.has_unsettled_effects();
    let runtime_settled = service.installs.runtime_cache().settle();
    drop(receipt);
    drop(service);
    drop(owner);
    let pins = library.wait_for_pins(Duration::from_secs(2)).await;
    let preserved = if matches!(&shutdown, Ok(Ok(())))
        && matches!(&observers, Ok(Ok(())))
        && matches!(&server, Ok(Ok(_)))
        && receipted
        && idle
        && !unsettled
        && runtime_settled.is_ok()
        && pins.is_ok()
    {
        Some(library.try_preserve())
    } else {
        None
    };
    let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(
            matches!(shutdown, Ok(Ok(()))),
            "resolution owner did not join"
        );
        assert!(
            remaining.is_none_or(|joined| joined),
            "disposable resolution caller did not join"
        );
        assert!(
            matches!(observers, Ok(Ok(()))),
            "queue observers did not join"
        );
        let requests = server
            .expect("HTTP server join timed out")
            .expect("HTTP server failed")
            .requests
            .iter()
            .map(|request| request.path().to_owned())
            .collect::<Vec<_>>();
        assert!(receipted && idle && !unsettled && runtime_settled.is_ok());
        assert!(
            pins.is_ok(),
            "profile capabilities remained after resolution joined"
        );
        assert!(
            matches!(preserved, Some(Ok(()))),
            "resolution fixture root did not preserve"
        );
        let (records, pending, queue, cached) = final_state.unwrap();
        assert!(pending.is_empty());
        assert!(queue.items.is_empty() && queue.active.is_none() && queue.failures.is_empty());
        assert_eq!(queue.registry_revision, registry_revision);
        assert!(absent(&root.path().join("cache/version_manifest_v2.json")));
        assert!(
            std::fs::read_dir(root.path().join("versions"))
                .unwrap()
                .next()
                .is_none()
        );
        assert_eq!(
            std::fs::read(&canary).unwrap(),
            b"preserve unrelated user bytes\n"
        );
        assert!(
            cache.is_file(),
            "the actual provider response was not persisted"
        );
        let (builds, state) = cached.expect("valid provider build was not cached");
        assert!(
            state.availability.fresh && state.availability.cache_hit && !state.availability.stale
        );
        assert_eq!(builds.len(), 1);
        let build = &builds[0];
        assert_eq!(
            loaders::parse_build_id(&build.build_id),
            Some((LoaderComponentId::Fabric, "1.21.4".into(), "0.16.14".into()))
        );
        assert_eq!(build.version_id, version_id);
        assert!(
            matches!(&build.install_source, loaders::LoaderInstallSource::ProfileJson { url } if url == "https://meta.fabricmc.net/v2/versions/loader/1.21.4/0.16.14/profile/json")
        );
        let (resolved, explicit, created, records_after, registered, cached_bytes) = match journey {
            Ok(verify) => verify(),
            Err(panic) => std::panic::resume_unwind(panic),
        };
        let (target, request, original, valid) = resolved.unwrap_or_else(|error| {
            panic!("fresh automatic selection was lost when a later provider lookup was unavailable: {error:?}; served routes: {requests:?}")
        });
        assert_eq!(
            target.selection_id(),
            "loader_auto|net.fabricmc.fabric-loader|1.21.4"
        );
        assert_eq!(target.version_id(), version_id);
        assert_eq!(target.minecraft_version(), "1.21.4");
        assert_eq!(target.loader_key(), "fabric");
        assert_eq!(
            request,
            InstallQueueRequest::Loader {
                component_id: LoaderComponentId::Fabric,
                build_id: build.build_id.clone()
            }
        );
        assert!(
            original && valid,
            "resolution did not retain its valid original Admission"
        );
        assert_eq!(
            requests,
            [
                "/v2/versions/loader/1.21.4",
                "/unavailable-resolution",
                "/unavailable-resolution"
            ]
        );
        assert!(matches!(explicit, Err(InstanceError::VersionUnavailable)));
        let created = created.expect("creation control was not reached").unwrap();
        assert_eq!(
            created["view_model"],
            serde_json::json!({
                "state_id": "created_install_unavailable", "tone": "warn",
                "title": "Instance created",
                "summary": "Instance created. Installation could not be queued.",
                "detail": "Use Install on this instance to try again."
            })
        );
        assert!(created.get("install_queue").is_none());
        assert_eq!(records.len(), 1);
        assert_eq!(records, records_after);
        assert!(registered);
        assert_eq!(created["id"], records[0].instance.id.as_str());
        assert_eq!(records[0].instance.name, "ProviderRefusal");
        assert_eq!(records[0].instance.version_id, version_id);
        assert_eq!(std::fs::read(&cache).unwrap(), cached_bytes);
    }));
    if let Err(panic) = verification {
        eprintln!(
            "Retained automatic resolution fixture: {}",
            root.keep().display()
        );
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn second_instance_reuses_exact_verified_install_without_requeueing() {
    let (_root, service, _) = fixture();
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    let before = service.installs.snapshot();
    let service = Arc::new(service);
    let first = service
        .create(super::super::create::tests::request("First ready instance"))
        .await
        .unwrap();
    let second = service
        .create(super::super::create::tests::request(
            "Second ready instance",
        ))
        .await
        .unwrap();
    assert_ne!(first.instance.id, second.instance.id);
    assert_eq!(second.view_model.summary, "Instance created.");
    assert_eq!(service.installs.snapshot(), before);
    assert_eq!(service.instances.registry().list().unwrap().len(), 2);
}

#[tokio::test]
async fn scanner_ready_artifact_drift_offers_install_without_masking_transient_blocks() {
    let (root, service, accounts) = fixture();
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    let instance = super::super::create::tests::create(&service.instances, "Readiness").await;
    let versions = service.installed().await.unwrap();
    select_unowned_microsoft_account(&accounts);
    let account_block = service.enrich(instance.clone(), &versions).await;
    assert_eq!(
        account_block.launch_action.primary_action,
        LaunchPrimaryAction::Blocked
    );
    assert!(account_block.status_detail.contains("account"));
    accounts
        .create_offline_with_preconditions(
            "FixturePlayer",
            crate::accounts::model::AccountPreconditions::default(),
        )
        .unwrap();
    let pin = service.instances.directories().library().admit().unwrap();
    let operation = pin.managed_library().unwrap();
    let publication =
        axial_minecraft::VersionBundlePublicationGuardForTest::acquire(&operation).unwrap();
    let busy = service.launch.preflight(instance.id.clone()).await;
    assert_eq!(busy.error.unwrap().code, LaunchError::InstanceBusy);
    let blocked = service.enrich(instance.clone(), &versions).await;
    assert_eq!(
        blocked.launch_action.primary_action,
        LaunchPrimaryAction::Blocked
    );
    assert_eq!(blocked.launch_action.label, "Waiting");
    assert!(blocked.needs_install.is_empty());
    drop(publication);
    let runtime_block = service.enrich(instance.clone(), &versions).await;
    assert_eq!(
        runtime_block.launch_action.primary_action,
        LaunchPrimaryAction::Blocked
    );
    assert_eq!(
        runtime_block.status_detail,
        "The selected Java executable is missing."
    );
    std::fs::write(
        root.path().join("versions/1.21.4/1.21.4.jar"),
        b"externally changed",
    )
    .unwrap();
    let scanned = service.installed().await.unwrap();
    assert!(
        scanned
            .iter()
            .any(|entry| entry.id == "1.21.4" && entry.launchable)
    );
    let preflight = service.launch.preflight(instance.id.clone()).await;
    assert_eq!(
        preflight.error.unwrap().code,
        LaunchError::InstallUnavailable
    );
    let drifted = service.enrich(instance, &scanned).await;
    assert_eq!(
        drifted.launch_action.primary_action,
        LaunchPrimaryAction::Install
    );
    assert_eq!(drifted.launch_action.label, "Install");
    assert_eq!(drifted.needs_install, "1.21.4");
    assert!(!drifted.launchable);
    assert!(drifted.install_target.is_some());
}

#[tokio::test]
async fn guarded_missing_install_evidence_offers_install_without_a_selected_account() {
    for drifted in [false, true] {
        let (root, service, _accounts) = fixture();
        let instance = super::super::create::tests::create(&service.instances, "Readiness").await;
        crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
        let versions = service.installed().await.unwrap();
        if drifted {
            std::fs::write(
                root.path().join("versions/1.21.4/1.21.4.jar"),
                b"externally changed",
            )
            .unwrap();
        } else {
            service
                .instances
                .registry()
                .storage()
                .transaction(|tx| -> Result<(), StorageError> {
                    tx.execute(
                        "DELETE FROM installed_versions WHERE version_id = '1.21.4'",
                        [],
                    )?;
                    Ok(())
                })
                .unwrap();
            service.installs.release_idle_preparations();
        }
        let preflight = service.launch.preflight(instance.id.clone()).await;
        assert_eq!(
            preflight.error.unwrap().code,
            LaunchError::InstallUnavailable
        );
        let missing = service.enrich(instance.clone(), &versions).await;
        assert_eq!(
            missing.launch_action.primary_action,
            LaunchPrimaryAction::Install
        );
        assert_eq!(missing.launch_action.label, "Install");
        assert_eq!(missing.needs_install, instance.version_id);
        assert!(!missing.launchable);
        assert_eq!(
            missing.install_target.unwrap().version_id,
            instance.version_id
        );
    }
}

#[cfg(unix)]
async fn accepted_setup_fixture() -> (tempfile::TempDir, SetupService, SetupWork) {
    use crate::content::provenance::{ContentManifest, MANIFEST_FILE, ManifestEntry};

    let (root, mut service, accounts) = fixture();
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    accounts
        .create_offline_with_preconditions(
            "FixturePlayer",
            crate::accounts::model::AccountPreconditions::default(),
        )
        .unwrap();
    use_probe_java(root.path(), &service, "");
    let client = ProviderClient::new(ClientConfig::default()).unwrap();
    let content = Arc::new(ContentService::new(client.clone()).unwrap());
    let mutations = Arc::new(ContentMutations::new(
        service.instances.directories().clone(),
        client,
        service.instances.tasks.clone(),
    ));
    let work = super::tests::pending_content_work(
        service.instances.clone(),
        content.clone(),
        mutations.clone(),
    )
    .await;
    let directory = work.instance().game_directory().read_projection().unwrap();
    let StoredSetupIntent::Content(stored) = &work.stored else {
        unreachable!()
    };
    let mut manifest = ContentManifest::default();
    for file in &stored.artifacts {
        manifest
            .try_upsert(
                ManifestEntry::managed(
                    file.canonical_id.clone(),
                    file.provider,
                    file.project_id.clone(),
                    file.version_id.clone(),
                    file.kind,
                    &file.file,
                    file.dependencies.clone(),
                    file.title.clone(),
                )
                .unwrap(),
            )
            .unwrap();
        std::fs::write(
            directory.join("resourcepacks").join(&file.file.filename),
            b"fixture",
        )
        .unwrap();
    }
    std::fs::write(
        directory.join(MANIFEST_FILE),
        manifest.encode_managed().unwrap(),
    )
    .unwrap();
    service.installs = Arc::new(
        service
            .installs
            .as_ref()
            .clone()
            .with_content(content.clone(), mutations.clone()),
    );
    (root, service.with_content(content, mutations), work)
}

#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_setup_is_finished_and_can_be_played() {
    let (_root, mut service, work) = accepted_setup_fixture().await;
    let instance = work.instance().record().instance.clone();
    let (restored, queue_id) =
        crate::install::queue::tests::interrupted_setup_fixture(&service.installs, &work).await;
    drop(work);
    let (content, mutations) = service.content.as_ref().unwrap();
    service.installs = Arc::new(restored.with_content(content.clone(), mutations.clone()));
    let service = Arc::new(service);
    service.resume_setup(&instance.id).await.unwrap();
    assert!(!has_pending(service.instances.registry().storage(), &instance.id).unwrap());
    assert_eq!(
        service.installs.status(&queue_id).unwrap().outcome,
        Some(crate::install::model::InstallOutcome::Succeeded)
    );
    let current = service
        .enrich(instance, &service.installed().await.unwrap())
        .await;
    assert!(current.launchable, "{}", current.status_detail);
}

#[tokio::test]
async fn detached_setup_resumes_after_ready_content_rollback_or_retains_refused_intent() {
    for (case, refuse_acknowledgement) in [
        ("acknowledged rollback resumes the same intent", false),
        ("refused acknowledgement retains the intent", true),
    ] {
        eprintln!("detached setup case: {case}");
        detached_setup_ready_resume(refuse_acknowledgement).await;
    }
}

async fn detached_setup_ready_resume(refuse_acknowledgement: bool) {
    use crate::{
        content::{model::CanonicalId, packs::PackArchive, provenance::MANIFEST_FILE},
        instances::from_pack::PreparedPackCreation,
        library::LibraryId,
    };
    use std::{io::Write, path::Path, process::Command, time::Duration};

    const ROOT: &str = "AXIAL_SETUP_READY_CRASH_ROOT";
    const LIBRARY: &str = "AXIAL_SETUP_READY_CRASH_LIBRARY";
    const ORIGINAL: &[u8] = b"{\"schema_version\":3,\"entries\":[]}\n";

    fn open(root: &Path, library_id: LibraryId) -> Arc<SetupService> {
        let (mut service, _) = open_fixture(root, library_id);
        let client = ProviderClient::new(ClientConfig::default()).unwrap();
        let content = Arc::new(ContentService::new(client.clone()).unwrap());
        let mutations = Arc::new(ContentMutations::new(
            service.instances.directories().clone(),
            client,
            service.instances.tasks.clone(),
        ));
        service.installs = Arc::new(
            service
                .installs
                .as_ref()
                .clone()
                .with_content(content.clone(), mutations.clone()),
        );
        Arc::new(service.with_content(content, mutations))
    }

    fn intent(service: &SetupService, id: &InstanceId) -> (String, String, String) {
        service
            .instances
            .registry()
            .storage()
            .read(|db| {
                db.query_row(
                    "SELECT plan_id,request_json,phase FROM instance_setups WHERE instance_id=?1",
                    [id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .map_err(StorageError::from)
            })
            .unwrap()
    }

    fn content_receipt(service: &SetupService, id: &InstanceId) -> Option<String> {
        service.instances.registry().storage().read(|db| {
            db.query_row(
                "SELECT receipt_json FROM content_batches WHERE instance_id=?1 AND length(CAST(receipt_json AS BLOB))<=65536",
                [id.as_str()], |row| row.get(0),
            ).optional().map_err(StorageError::from)
        }).unwrap()
    }

    fn public_before(game: &Path) {
        assert_eq!(std::fs::read(game.join(MANIFEST_FILE)).unwrap(), ORIGINAL);
        assert_eq!(
            std::fs::read(game.join("config/user.txt")).unwrap(),
            b"unrelated"
        );
        assert!(!game.join("config/accepted.txt").exists());
    }

    if let Some(root) = std::env::var_os(ROOT) {
        let root = std::path::PathBuf::from(root);
        assert_eq!(root.canonicalize().unwrap(), root);
        let service = open(
            &root,
            LibraryId::parse(&std::env::var(LIBRARY).unwrap()).unwrap(),
        );
        crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (path, bytes) in [
            ("modrinth.index.json", br#"{"formatVersion":1,"game":"minecraft","versionId":"fixture-v1","name":"Accepted fixture","dependencies":{"minecraft":"1.21.4"},"files":[]}"#.as_slice()),
            ("overrides/config/accepted.txt", b"accepted payload".as_slice()),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        let prepared = PreparedPackCreation::new(
            CanonicalId("modrinth:accepted-fixture".into()),
            "fixture-v1".into(),
            PackArchive::read(zip.finish().unwrap().into_inner()).unwrap(),
            "vanilla|1.21.4",
        )
        .unwrap();
        let stored: StoredSetupIntent = serde_json::from_value(serde_json::json!({
            "kind":"modpack", "canonical_id":"modrinth:accepted-fixture", "version_id":"fixture-v1",
            "selection_id":"vanilla|1.21.4", "installed_version_id":"1.21.4",
            "minecraft_version":"1.21.4", "loader_key":"vanilla",
            "archive_fingerprint":prepared.plan().fingerprint(),
            "install":{"kind":"vanilla", "version_id":"1.21.4"}
        }))
        .unwrap();
        let request_json = serde_json::to_string(&stored).unwrap();
        let admitted = service
            .instances
            .create_admitted(
                CreateInstanceRequest {
                    name: "Detached setup rollback".into(),
                    selection_id: "vanilla|1.21.4".into(),
                    ..Default::default()
                },
                CreateTarget {
                    selection_id: "vanilla|1.21.4".into(),
                    version_id: "1.21.4".into(),
                    minecraft_version: "1.21.4".into(),
                    loader_key: "vanilla".into(),
                },
                service
                    .instances
                    .creation_admission_for_tests()
                    .await
                    .unwrap(),
                SetupIntent {
                    plan_id: uuid::Uuid::new_v4().to_string(),
                    request_json: request_json.clone(),
                    archive: None,
                },
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let id = admitted.record().instance.id.clone();
        let game = root.join("instances").join(id.as_str());
        std::fs::write(game.join(MANIFEST_FILE), ORIGINAL).unwrap();
        std::fs::write(game.join("config/user.txt"), b"unrelated").unwrap();
        let accepted = intent(&service, &id);
        let (content, mutations) = service.content.as_ref().unwrap();
        let work = SetupWork {
            instances: service.instances.clone(),
            content: content.clone(),
            mutations: mutations.clone(),
            admitted,
            stored,
            request_json,
            prepared_pack: Some(prepared),
        };
        let observer = service.clone();
        let progress = Arc::new(move |event: axial_minecraft::DownloadProgress| {
            if event.phase != "content_commit" || event.current != 0 {
                return;
            }
            assert_eq!(event.total, 1);
            assert!(!event.done);
            assert_eq!(intent(&observer, &id), accepted);
            public_before(&game);
            assert!(observer.content.as_ref().unwrap().1.has_unsettled_effects());
            std::process::exit(42);
        });
        let result = service
            .instances
            .tasks
            .try_spawn(work.clone(), move |cancel| async move {
                work.execute(&cancel, progress).await
            })
            .unwrap()
            .join()
            .await;
        panic!("accepted setup did not reach its Content Ready boundary: {result:?}");
    }

    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let library_id = LibraryId::new();
    // The child enters the crash branch before any case-specific work.
    let selector = "instances::setup::readiness_tests::detached_setup_resumes_after_ready_content_rollback_or_retains_refused_intent";
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", selector, "--nocapture"])
        .env(ROOT, root.path())
        .env(LIBRARY, library_id.to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let timed_out = child.try_wait().unwrap().is_none();
    if timed_out {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        !timed_out && output.status.code() == Some(42),
        "Ready boundary not reached: {:?}; {} {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let service = open(root.path(), library_id);
    let records = service.instances.registry().list().unwrap();
    assert_eq!(records.len(), 1);
    let original = &records[0];
    let id = &original.instance.id;
    let game = root.path().join("instances").join(id.as_str());
    let accepted = intent(&service, id);
    assert_eq!(accepted.2, "pending");
    public_before(&game);
    assert!(!service.installs.has_setup_work(id));
    assert!(
        crate::content::install::has_pending(service.instances.registry().storage(), id).unwrap()
    );
    let original_receipt = content_receipt(&service, id).unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&original_receipt).unwrap();
    let operation = uuid::Uuid::parse_str(receipt["operation_id"].as_str().unwrap()).unwrap();
    let private = game.join(format!(".axial-content-{}", operation.simple()));
    assert!(
        std::fs::symlink_metadata(&private)
            .unwrap()
            .file_type()
            .is_dir()
    );
    if refuse_acknowledgement {
        service.instances.registry().storage().transaction(|db| {
            db.execute_batch(&format!(
                "CREATE TRIGGER refuse_setup_content_acknowledgement BEFORE DELETE ON content_batches WHEN OLD.instance_id='{id}' AND OLD.operation_id='{operation}' BEGIN SELECT RAISE(ABORT, 'injected Content acknowledgement refusal'); END;"
            )).map_err(StorageError::from)
        }).unwrap();
    }
    let stored: StoredSetupIntent = serde_json::from_str(&accepted.1).unwrap();
    let expected = stored.queue_request(&original.instance);
    let writer = service
        .instances
        .directories()
        .exclusions()
        .try_acquire(
            std::iter::empty::<String>(),
            [crate::install::queue::library_artifact(
                &library_id.to_string(),
            )],
        )
        .unwrap();
    let blocker = service
        .installs
        .enqueue(InstallQueueRequest::Vanilla {
            version_id: "1.20.1".into(),
        })
        .await
        .unwrap()
        .started_install
        .unwrap()
        .install_id;
    let response = tokio::time::timeout(Duration::from_secs(5), service.resume_setup(id)).await;
    let private_removed = matches!(
        std::fs::symlink_metadata(&private),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    let after = intent(&service, id);
    let content_pending =
        crate::content::install::has_pending(service.instances.registry().storage(), id).unwrap();
    let content_unsettled = service.content.as_ref().unwrap().1.has_unsettled_effects();
    let after_receipt = content_receipt(&service, id);
    let content_queue_rows: i64 = service
        .instances
        .registry()
        .storage()
        .read(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM install_queue WHERE request_json=?1",
                [serde_json::to_string(&expected).unwrap()],
                |row| row.get(0),
            )
            .map_err(StorageError::from)
        })
        .unwrap();
    let attached = service.installs.has_setup_work(id);
    let queued = service.installs.snapshot();
    service.installs.close_admission();
    service
        .instances
        .tasks
        .shutdown(Duration::from_secs(2))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), service.installs.join_observers())
        .await
        .unwrap()
        .unwrap();
    let shutdown = service.instances.tasks.shutdown_receipt().unwrap();
    service.release_shutdown_admissions(&shutdown).unwrap();
    service.installs.shutdown_queued().unwrap();
    drop(writer);
    service
        .instances
        .directories()
        .library()
        .try_preserve()
        .unwrap();

    assert_eq!(after, accepted);
    assert_eq!(
        service.instances.registry().get_record(id).unwrap(),
        *original
    );
    public_before(&game);
    assert!(
        private_removed,
        "Ready rollback must remove its exact private directory before Content acknowledgement"
    );
    assert_eq!(content_receipt(&service, id), after_receipt);
    if refuse_acknowledgement {
        assert!(matches!(
            response.expect("bounded setup resume"),
            Err(InstanceError::SettlementRequired)
        ));
        assert!(content_pending && content_unsettled);
        assert_eq!(after_receipt.as_deref(), Some(original_receipt.as_str()));
        assert!(!attached && queued.active.is_none());
        assert_eq!(content_queue_rows, 0);
        assert_eq!(queued.items.len(), 1);
        assert_eq!(queued.items[0].queue_id, blocker);
        return;
    }
    assert!(
        !content_pending && !content_unsettled,
        "rollback must retire only the Content receipt"
    );
    assert_eq!(content_queue_rows, 1);
    let response = response
        .expect("setup resume must finish within its bound")
        .expect("proven Content rollback must requeue the same accepted setup");
    assert_eq!(response.instance.id, *id);
    assert_eq!(response.view_model.state_id, "setup_queued");
    assert!(attached && queued.active.is_none());
    let mut others = queued.items.iter().filter(|item| item.queue_id != blocker);
    let item = others.next().unwrap();
    let content = item.install_item.content.as_ref().unwrap();
    assert_eq!(
        InstallQueueRequest::Content {
            instance_id: content.instance_id.clone(),
            label: content.label.clone(),
            action: content.action.clone(),
        },
        expected
    );
    let status = service.installs.status(&item.queue_id).unwrap();
    assert!(!status.done && status.outcome.is_none());
    assert_eq!(status.view_model.phase_id, "queued");
}

#[tokio::test]
async fn create_view_download_indicators_use_settled_install_and_scanner_status() {
    let (root, mut service, _) = fixture();
    service.loader_catalog_fixture = Some(stale_loader_catalog());
    let service = Arc::new(service);
    let initial = service.create_view(None).await.unwrap();
    assert!(
        initial
            .versions
            .iter()
            .all(|row| row.download_state == "none")
    );
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    fn state(view: &CreateView) -> &str {
        &view
            .versions
            .iter()
            .find(|row| row.minecraft_version_id == "1.21.4")
            .unwrap()
            .download_state
    }
    assert_eq!(state(&service.create_view(None).await.unwrap()), "full");
    let loader = service
        .create_view(Some(LoaderComponentId::Fabric.as_str()))
        .await
        .unwrap();
    assert_eq!(loader.versions[0].download_state, "base");
    assert!(
        !loader.versions[0].create_enabled,
        "the base does not authorize a stale loader choice"
    );
    std::fs::write(root.path().join("versions/1.21.4/1.21.4.jar"), b"changed").unwrap();
    assert_eq!(
        state(&service.create_view(None).await.unwrap()),
        "full",
        "displayed installation is not a full-payload integrity attestation"
    );
    std::fs::remove_file(root.path().join("versions/1.21.4/1.21.4.jar")).unwrap();
    assert_eq!(
        state(&service.create_view(None).await.unwrap()),
        "none",
        "a settled metadata row alone must not override an incomplete scan"
    );
}

#[tokio::test]
async fn offline_loader_creation_reuses_only_the_exact_preferred_verified_build() {
    let (root, mut service, _) = fixture();
    let catalog = stale_loader_catalog();
    let installed = catalog.builds[0].clone();
    service.loader_catalog_fixture = Some(catalog);
    let mut service = Arc::new(service);
    let selection = "loader_auto|net.fabricmc.fabric-loader|1.21.4";
    assert!(matches!(
        service.resolve(selection).await,
        Err(InstanceError::VersionUnavailable)
    ));
    let absent = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(!absent.auto.enabled);
    assert!(absent.auto.disabled_reason.is_some());
    assert!(!absent.builds[0].enabled);
    crate::install::queue::tests::install_ready_fixture(&service.installs, "1.21.4").await;
    crate::install::queue::tests::install_ready_fixture(&service.installs, &installed.version_id)
        .await;
    let scanned = service.installed().await.unwrap();
    assert!(scanned.iter().any(|entry| {
        entry.id == installed.version_id
            && entry.launchable
            && entry.loader.as_ref().is_some_and(|loader| {
                loader.component_id == installed.component_id
                    && loader.build_id == installed.build_id
            })
    }));
    let loader_rows = service
        .create_view(Some(LoaderComponentId::Fabric.as_str()))
        .await
        .unwrap();
    assert_eq!(loader_rows.versions[0].download_state, "full");
    assert!(loader_rows.versions[0].create_enabled);
    let available = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(available.auto.enabled);
    assert!(available.auto.disabled_reason.is_none());
    assert!(available.builds[0].enabled && available.builds[0].installed);
    let before = service.installs.snapshot();
    let (target, request, _) = service.resolve(selection).await.unwrap();
    assert_eq!(target.version_id(), installed.version_id);
    assert_eq!(
        request,
        InstallQueueRequest::Loader {
            component_id: installed.component_id,
            build_id: installed.build_id.clone()
        }
    );
    let exact = format!(
        "loader_build|{}|{}",
        installed.component_id.as_str(),
        installed.build_id
    );
    assert_eq!(
        service.resolve(&exact).await.unwrap().0.version_id(),
        installed.version_id
    );
    let mut newer = installed.clone();
    newer.loader_version = "0.16.15".into();
    newer.build_id = loaders::build_id_for(newer.component_id, "1.21.4", "0.16.15");
    newer.version_id =
        loaders::installed_version_id_for(newer.component_id, "1.21.4", "0.16.15").unwrap();
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .builds = vec![newer, installed.clone()];
    assert!(
        matches!(
            service.resolve(selection).await,
            Err(InstanceError::VersionUnavailable)
        ),
        "automatic selection must not substitute an older installed build for the preferred build"
    );
    let choices = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(!choices.auto.enabled);
    assert!(choices.auto.disabled_reason.is_some());
    assert!(choices.builds[0].recommended && !choices.builds[0].enabled);
    assert!(choices.builds[1].installed && choices.builds[1].enabled);
    assert_eq!(
        service.resolve(&exact).await.unwrap().0.version_id(),
        installed.version_id,
        "the older explicit installed choice remains usable"
    );
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .state
        .availability
        .fresh = true;
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .state
        .availability
        .stale = false;
    let fresh = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(fresh.auto.enabled && fresh.builds[0].enabled);
    Arc::get_mut(&mut service)
        .unwrap()
        .loader_catalog_fixture
        .as_mut()
        .unwrap()
        .builds
        .clear();
    let empty = service
        .loader_builds(LoaderComponentId::Fabric.as_str(), "1.21.4")
        .await
        .unwrap();
    assert!(!empty.auto.enabled && empty.auto.disabled_reason.is_some());
    Arc::get_mut(&mut service).unwrap().loader_catalog_fixture = Some(stale_loader_catalog());
    let created = service
        .create(CreateInstanceRequest {
            name: "Offline Fabric".into(),
            selection_id: selection.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(created.instance.version_id, installed.version_id);
    assert_eq!(service.installs.snapshot(), before);
    std::fs::write(
        root.path()
            .join(format!("versions/{0}/{0}.jar", installed.version_id)),
        b"changed",
    )
    .unwrap();
    assert!(matches!(
        service.resolve(selection).await,
        Err(InstanceError::VersionUnavailable)
    ));
}

#[tokio::test]
async fn first_instance_still_queues_uninstalled_runtime() {
    let (_root, service, _) = fixture();
    let pin = service.instances.directories().library().admit().unwrap();
    let blocker = service
        .instances
        .directories()
        .exclusions()
        .try_acquire_read_artifacts(
            std::iter::empty::<String>(),
            [crate::install::queue::library_artifact(
                &pin.library_id().to_string(),
            )],
        )
        .unwrap();
    let service = Arc::new(service);
    let library = pin.managed_library().unwrap();
    let publication = library.reserve_publication().await.unwrap();
    let request = super::super::create::tests::request("First installation");
    let mut create = Box::pin(service.create(request));
    let waiting = tokio::time::timeout(std::time::Duration::from_millis(50), &mut create).await;
    drop(publication);
    let waited = waiting.is_err();
    let created = match waiting {
        Ok(result) => result,
        Err(_) => create.await,
    };
    service.installs.shutdown_queued().unwrap();
    drop(blocker);
    created.unwrap();
    let queue = service.installs.snapshot();
    assert!(waited);
    assert!(queue.active.is_none());
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.items[0].install_item.version_id, "1.21.4");
}
