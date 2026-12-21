use super::*;

#[test]
fn managed_vanilla_uses_the_same_metadata_threshold_with_either_optimization_setting() {
    use crate::launch::{jvm, resources};
    use crate::settings::InstanceSettings;

    let host = resources::HostResources::sample(16384, 3800, 12584, None);
    for auto_optimize in [false, true] {
        let settings = InstanceSettings {
            auto_optimize,
            ..Default::default()
        }
        .effective(&Default::default())
        .unwrap();
        let mut options = launch_options(&settings, 4096, 512).unwrap();
        options.defer_metadata_gc = resources::has_startup_headroom(&host, 4096);
        for (major, size) in [(21, 64), (25, 128)] {
            options.launcher_args = jvm::automatic_args(major);
            let mut args = Vec::new();
            jvm::append_launcher_args(&mut args, &options);
            assert_eq!(args, [format!("-XX:MetaspaceSize={size}M")]);
        }
    }
}

#[cfg(unix)]
async fn preflight_fixture() -> (tempfile::TempDir, LaunchCoordinator, InstanceId) {
    preflight_fixture_with_credentials(Arc::new(
        crate::accounts::credential_store::CredentialStore::isolated_for_tests(),
    ))
    .await
}

#[cfg(unix)]
async fn preflight_fixture_with_credentials(
    credentials: Arc<crate::accounts::credential_store::CredentialStore>,
) -> (tempfile::TempDir, LaunchCoordinator, InstanceId) {
    use crate::skins::{ProfileMedia, library::SavedSkinLibrary, store::SavedSkinStore};
    use std::os::unix::fs::PermissionsExt;

    let (root, directories, storage, request) = recovery_fixture().await;
    let tasks = TaskOwner::new(16).unwrap();
    let cache = axial_minecraft::ManagedRuntimeCache::isolated_for_test().unwrap();
    let installs = InstallQueue::new(
        storage.clone(),
        directories.library().clone(),
        directories.exclusions().clone(),
        tasks.clone(),
        cache.clone(),
    )
    .unwrap()
    .with_physical_work(crate::install::artifacts::tests::fixture_physical_work());
    crate::install::queue::tests::install_ready_fixture(&installs, "1.20.1").await;
    let pin = directories.library().admit().unwrap();
    let installed = installs.ready_version(&pin, "1.20.1").await.unwrap();
    let major = installed.version().java_version.major_version;
    let version = if major == 8 {
        "1.8.0_312".into()
    } else {
        format!("{major}.0.3")
    };
    let java = root.path().join("probe-java");
    std::fs::write(&java, format!(
        "#!/bin/sh\nprobe_dir=${{0%/*}}\nprintf '%s\\n' \"$$\" > \"$probe_dir/probe-started\"\nwhile [ ! -f \"$probe_dir/probe-release\" ]; do sleep 0.01; done\nif [ -f \"$probe_dir/probe-fail\" ]; then exit 1; fi\nprintf 'java.version = {version}\\nos.arch = {}\\njava.vendor = Eclipse Adoptium\\n' >&2\n",
        std::env::consts::ARCH,
    )).unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = Arc::new(SettingsStore::new(storage.clone()).unwrap());
    settings
        .update(
            serde_json::from_value(serde_json::json!({
                "expected_revision":0, "performance_mode":"vanilla",
                "java_path_override":java.to_str().unwrap(),
            }))
            .unwrap(),
        )
        .unwrap();
    let accounts = Arc::new(AccountDirectory::new(storage.clone()).unwrap());
    accounts
        .create_offline_with_preconditions(
            "Preflight",
            crate::accounts::model::AccountPreconditions::default(),
        )
        .unwrap();
    let auth = Arc::new(AuthService::new(
        accounts.clone(),
        credentials,
        tasks.clone(),
    ));
    let compositions =
        CompositionService::new(storage.clone(), directories.clone(), tasks.clone()).unwrap();
    let root_pin = directories.library().admit_application_root().unwrap();
    let skins = ProfileMedia::new(
        Arc::new(SavedSkinLibrary::new(
            SavedSkinStore::new(storage),
            root_pin.clone(),
        )),
        accounts.clone(),
        auth.clone(),
        tasks.clone(),
        root_pin,
    )
    .unwrap();
    let coordinator = LaunchCoordinator::new(
        directories,
        accounts,
        settings,
        installs,
        RuntimeDiscovery::new(cache, tasks.clone())
            .with_probe_timeout_for_test(std::time::Duration::from_secs(60)),
        compositions,
        auth,
        skins,
        SessionManager::new(tasks.clone()),
        tasks,
    );
    (root, coordinator, request.instance_id)
}

#[cfg(unix)]
async fn wait_for_preflight_probe(
    root: &std::path::Path,
) -> Result<i32, tokio::time::error::Elapsed> {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            // Redirection creates the file before printf writes its PID.
            if let Some(pid) = std::fs::read_to_string(root.join("probe-started"))
                .ok()
                .and_then(|value| value.strip_suffix('\n')?.parse::<i32>().ok())
                .filter(|pid| *pid > 1)
            {
                return pid;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
}

#[cfg(unix)]
async fn assert_runtime_failure_keeps_safe_cause(missing: bool, launch: bool) {
    let (root, coordinator, id) = preflight_fixture().await;
    let storage = Arc::new(MetadataStore::open(root.path().join("metadata.sqlite")).unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    let intents =
        LaunchIntents::restore(storage.clone(), reports.clone(), &coordinator.instances).unwrap();
    let coordinator = coordinator.with_intents(intents);
    let before = coordinator.instances.registry().get_live(&id).unwrap();
    let game = coordinator
        .instances
        .admit_read(&id)
        .unwrap()
        .game_directory()
        .read_projection()
        .unwrap();
    let canary = game.join("runtime-refusal-canary.txt");
    std::fs::write(&canary, b"preserve instance files").unwrap();
    let game_names = || {
        let mut names = std::fs::read_dir(&game)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    let names_before = game_names();
    let pin = coordinator.instances.library().admit().unwrap();
    let installed = coordinator
        .installs
        .ready_version(&pin, "1.20.1")
        .await
        .unwrap();
    let version = installed.version();
    let required =
        axial_minecraft::effective_java_version_for("1.20.1", &version.kind, &version.java_version)
            .major_version;
    let actual = required + 1;
    let java = root.path().join("probe-java");
    let expected = if missing {
        std::fs::remove_file(&java).unwrap();
        "The selected Java executable is missing.".to_owned()
    } else {
        std::fs::write(
            &java,
            format!(
                "#!/bin/sh\nprobe_dir=${{0%/*}}\nif [ \"$#\" -ne 2 ] || [ \"$1\" != '-XshowSettings:properties' ] || [ \"$2\" != '-version' ]; then\n  printf 'unexpected game invocation' > \"$probe_dir/game-started\"\n  exit 1\nfi\nprintf '%s\\n' \"$$\" > \"$probe_dir/probe-started\"\nprintf 'private-probe-output --accessToken private-probe-token\\njava.version = {actual}.0.3\\nos.arch = {}\\njava.vendor = PrivateProbeVendor\\n' >&2\n",
                std::env::consts::ARCH,
            ),
        )
        .unwrap();
        format!("Java {required} is required; the selected executable provides Java {actual}.")
    };
    let mut request = request();
    request.instance_id = id.clone();
    request.username = Some(
        coordinator
            .accounts
            .capture_selected()
            .unwrap()
            .display_name()
            .to_owned(),
    );
    let key = request.intent_key.clone().unwrap();
    let response = if launch {
        coordinator
            .launch(request.clone())
            .await
            .map(|_| None)
            .unwrap_or_else(|error| Some(LaunchErrorResponse::from(error)))
    } else {
        let result = coordinator.preflight(id.clone()).await;
        assert!(!result.launchable);
        result.error
    };
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    assert!(coordinator.tasks.status().is_idle());
    assert!(coordinator.sessions.snapshots().is_empty());
    assert!(reports.list_recent(10).unwrap().is_empty());
    assert!(!root.path().join("game-started").exists());
    if missing {
        assert!(!root.path().join("probe-started").exists());
    } else {
        let pid: i32 = std::fs::read_to_string(root.path().join("probe-started"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
    assert_eq!(
        coordinator.instances.registry().get_live(&id).unwrap(),
        before
    );
    assert_eq!(game_names(), names_before);
    assert_eq!(std::fs::read(canary).unwrap(), b"preserve instance files");
    crate::install::artifacts::tests::admitted(|workers| installed.revalidate(workers)).unwrap();
    let pending: i64 = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT (SELECT count(*) FROM performance_operations) + (SELECT count(*) FROM performance_commands) + (SELECT count(*) FROM content_batches) + (SELECT count(*) FROM launch_intents WHERE state != 'rejected')",
                [],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(pending, 0);
    let response = response.expect("the runtime refusal must reach the consumer");
    let wire = serde_json::to_value(&response).unwrap();
    assert_eq!(wire["code"], "runtime_unavailable");
    if launch {
        let Some(LaunchIntentStatus::Rejected { error }) = coordinator.intent(&key).unwrap() else {
            panic!("the launch refusal must settle its intent");
        };
        assert_eq!(serde_json::to_value(error).unwrap(), wire);
        let replay = coordinator.launch(request).await.unwrap_err();
        assert_eq!(
            serde_json::to_value(LaunchErrorResponse::from(replay)).unwrap(),
            wire
        );
    } else {
        assert!(coordinator.intent(&key).unwrap().is_none());
    }
    let serialized = wire.to_string();
    for private in [
        root.path().to_str().unwrap(),
        "probe-java",
        "private-probe-output",
        "private-probe-token",
        "PrivateProbeVendor",
        "--accessToken",
        "-XshowSettings:properties",
    ] {
        assert!(
            !serialized.contains(private),
            "private runtime detail escaped"
        );
    }
    assert_eq!(
        wire,
        serde_json::json!({"code":"runtime_unavailable", "error":expected})
    );
    if missing && launch {
        let saved: String = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT error FROM launch_intents WHERE intent_key=?1 AND state='rejected'",
                    [&key],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        drop(installed);
        drop(pin);
        drop(coordinator);
        drop(reports);
        drop(storage);
        let storage = Arc::new(MetadataStore::open(root.path().join("metadata.sqlite")).unwrap());
        let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
        let library = match crate::library::LibraryLifecycle::open(root.path()) {
            crate::library::LibraryOpenOutcome::Ready(library) => library,
            other => panic!("reopened fixture root: {other:?}"),
        };
        let directories = InstanceDirectories::new(
            crate::instances::directory::Registry::new(storage.clone()),
            library,
            crate::tasks::Exclusions::new(),
        );
        let reopened = LaunchIntents::restore(storage, reports, &directories).unwrap();
        let status = reopened.snapshot(&key).unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&saved).unwrap(),
            serde_json::json!({"runtime_failure":"missing"})
        );
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({"state":"rejected", "error":wire})
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_reserves_observed_damage_revalidation_before_publication() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let client = root.path().join("versions/1.20.1/1.20.1.jar");
    std::fs::remove_file(&client).unwrap();
    let mut ordinary = coordinator.preflight_projection(None, InventoryBudget::projection());
    ordinary.diagnostics = true;
    let damaged = coordinator
        .preflight_with_projection(id.clone(), &mut ordinary)
        .await;
    drop(ordinary);
    let source =
        axial_minecraft::known_good::managed_version_bundle_activation_source_fixture_for_test(
            "1.20.1",
        )
        .unwrap();
    let files = crate::install::artifacts::ActivatedVersion::from_source(&source)
        .files
        .len() as u64;
    let mut limited = coordinator.preflight_projection(None, InventoryBudget::projection());
    limited.diagnostics = true;
    let scan_checks =
        crate::catalog::installed_snapshot(&coordinator.instances.library().admit().unwrap())
            .await
            .unwrap()
            .entry_count();
    limited
        .budget
        .lock()
        .unwrap()
        .reserve_checks(1_000_000 - 1 - 2 * files - scan_checks)
        .unwrap();
    let exhausted = coordinator
        .preflight_with_projection(id, &mut limited)
        .await;
    drop(limited);
    let stopped = coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await;
    stopped.unwrap();
    assert_eq!(
        damaged.error.map(|error| error.code),
        Some(LaunchError::InstallUnavailable)
    );
    assert_eq!(
        exhausted.error.map(|error| error.code),
        Some(LaunchError::AtCapacity)
    );
    assert!(!exhausted.launchable);
    assert!(!client.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn missing_or_wrong_java_keeps_a_safe_cause_for_preflight_and_launch() {
    for (missing, launch) in [(true, false), (false, false), (true, true), (false, true)] {
        assert_runtime_failure_keeps_safe_cause(missing, launch).await;
    }
}

#[test]
fn an_early_runtime_serves_only_the_requirement_of_the_verified_version() {
    let expected = axial_minecraft::launch::expected_java("1.20.1");
    assert_eq!(
        adopt(Some((expected.clone(), "found")), &expected),
        Some("found")
    );
    let other = |component: &str, major_version| axial_minecraft::JavaVersion {
        component: component.into(),
        major_version,
    };
    let changed = [
        other("java-runtime-delta", expected.major_version),
        other(&expected.component, expected.major_version + 4),
    ];
    for required in changed {
        assert_eq!(adopt(Some((expected.clone(), "found")), &required), None);
    }
    assert_eq!(adopt::<&str>(None, &expected), None);
}

// The cache has no runtime. The early search provisions nothing and the
// original path still owns the refusal, including after cancellation.
#[cfg(unix)]
#[tokio::test]
async fn early_java_search_never_provisions_and_keeps_cancellation() {
    let (_root, coordinator, id) = preflight_fixture().await;
    let settings = coordinator.settings.current().unwrap();
    coordinator
        .settings
        .update(
            serde_json::from_value(serde_json::json!({
                "expected_revision": settings.revision, "java_path_override": "",
            }))
            .unwrap(),
        )
        .unwrap();
    let cache = coordinator.runtimes.cache().root().to_owned();
    let entries = || std::fs::read_dir(&cache).unwrap().count();
    let before = entries();
    let java = axial_minecraft::launch::expected_java("1.20.1");
    let cancellation = CancellationToken::new();
    assert!(
        coordinator
            .runtimes
            .find_installed(&java, &cancellation)
            .await
            .is_none()
    );
    cancellation.cancel();
    assert!(
        coordinator
            .runtimes
            .find_installed(&java, &cancellation)
            .await
            .is_none()
    );
    let mut request = request();
    request.instance_id = id.clone();
    request.username = None;
    let native_retention = Mutex::new(None);
    let admitted = coordinator.admit(&id).unwrap();
    let libraries = Arc::new(super::super::libraries::Retention::new(
        admitted.game_directory().clone(),
    ));
    let result = coordinator
        .prepare(
            admitted,
            &request,
            &cancellation,
            &native_retention,
            libraries.clone(),
            super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
        )
        .await;
    super::super::libraries::settle(libraries).await;
    assert!(matches!(
        result,
        Err(LaunchError::RuntimeFailure(JavaDiscoveryError::Cancelled))
    ));
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(entries(), before);
    assert_eq!(
        coordinator
            .runtimes
            .probes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn runtime_failure_keeps_existing_code_and_current_deserialization() {
    let cause = JavaDiscoveryError::IncompatibleVersion {
        required: 17,
        actual: 21,
    };
    let response = LaunchErrorResponse::from(LaunchError::RuntimeFailure(cause.clone()));
    assert_eq!(response.error, cause.to_string());
    let code = serde_json::to_value(response.code).unwrap();
    assert_eq!(code, serde_json::json!("runtime_unavailable"));
    assert_eq!(
        serde_json::from_value::<LaunchError>(code).unwrap(),
        LaunchError::RuntimeUnavailable
    );
    assert!(
        serde_json::from_value::<LaunchError>(serde_json::json!({
            "runtime_failure": {"required":17, "actual":21}
        }))
        .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn known_missing_ownership_blocks_preflight_and_implicit_refresh() {
    use crate::accounts::{
        credential_store::CredentialStore, credentials::Credentials, microsoft::MinecraftProfile,
        model::MicrosoftIdentity, session::AuthError,
    };

    let credentials = Arc::new(CredentialStore::isolated_for_tests());
    let (root, coordinator, id) = preflight_fixture_with_credentials(credentials.clone()).await;
    let profile = uuid::Uuid::new_v4();
    let account_id = profile.to_string();
    // A refresh regression may schedule work, but cannot contact a provider.
    let secrets = Credentials::new(
        "private-microsoft-token".into(),
        None,
        u64::MAX,
        "private-minecraft-token".into(),
        u64::MAX,
    )
    .unwrap();
    let fence = credentials.begin_change(&account_id, 0).await.unwrap();
    let receipt = credentials.save(&fence, secrets.clone()).await.unwrap();
    let mut identity = MicrosoftIdentity {
        login_id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile.simple().to_string(),
        display_name: "UnownedPlayer".into(),
        credential_revision: receipt.revision(),
        profile: MinecraftProfile {
            id: profile.simple().to_string(),
            name: "UnownedPlayer".into(),
            skins: vec![],
            capes: vec![],
        },
        owns_minecraft_java: false,
    };
    let capture = coordinator
        .accounts
        .commit_microsoft(
            coordinator.accounts.selection_revision().unwrap(),
            identity.clone(),
        )
        .unwrap();
    assert_eq!(
        coordinator.auth.credentials(&capture).await.unwrap(),
        secrets
    );
    assert!(matches!(
        coordinator.auth.launch_credentials(&capture).await,
        Err(AuthError::OwnershipMissing)
    ));
    let secure_before = credentials.status(&account_id).await.unwrap();
    let preflight = coordinator.preflight(id.clone()).await;
    let mut work = coordinator.tasks.subscribe();
    let prepared = coordinator.prepare_auth(capture.clone()).await;
    let implicit_refresh = work.has_changed().unwrap();
    work.borrow_and_update();
    let unchanged = coordinator.accounts.validate_capture(&capture).is_ok();
    let secure_after = credentials.status(&account_id).await.unwrap();
    let probe_absent = !root.path().join("probe-started").exists();
    assert_eq!(
        coordinator.auth.credentials(&capture).await.unwrap(),
        secrets
    );

    identity.owns_minecraft_java = true;
    coordinator
        .accounts
        .refresh_account_microsoft(&capture, identity)
        .unwrap();
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let owned = coordinator.preflight(id).await;
    let stale = coordinator.prepare_auth(capture).await;
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    credentials
        .task_owner()
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();

    assert!(!preflight.launchable && probe_absent);
    assert_eq!(
        preflight.error.unwrap().code,
        LaunchError::OnlineAccountUnavailable
    );
    assert!(matches!(
        prepared,
        Err(LaunchError::OnlineAccountUnavailable)
    ));
    assert!(
        !implicit_refresh,
        "known false ownership must not schedule a refresh"
    );
    assert!(unchanged);
    assert_eq!(secure_after, secure_before);
    assert!(owned.launchable, "{owned:?}");
    assert!(matches!(stale, Err(LaunchError::AccountChanged)));
    assert!(coordinator.sessions.snapshots().is_empty());
    assert!(coordinator.tasks.status().is_idle());
}

#[cfg(unix)]
#[tokio::test]
async fn historical_fml_client_requires_install_before_launch() {
    use crate::instances::create::{CreateInstanceRequest, CreateTarget, InstanceService};
    use base64::Engine;
    use std::io::{Cursor, Write};
    use std::time::Duration;

    let (root, mut coordinator, _) = preflight_fixture().await;
    let storage = Arc::new(MetadataStore::open(root.path().join("metadata.sqlite")).unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    coordinator.sessions = SessionManager::with_reports(coordinator.tasks.clone(), reports.clone());
    let intents = LaunchIntents::restore(storage, reports.clone(), &coordinator.instances).unwrap();
    let coordinator = coordinator.with_intents(intents);
    let target = CreateTarget::loader_for_tests(
        axial_minecraft::LoaderComponentId::Forge,
        "1.4.7",
        "6.6.2.534",
    )
    .unwrap();
    let version_id = target.version_id().to_owned();
    let instances = InstanceService::new(coordinator.instances.clone(), coordinator.tasks.clone());
    let instance = instances
        .create(
            CreateInstanceRequest {
                name: "Historical FML".into(),
                selection_id: target.selection_id().into(),
                ..Default::default()
            },
            target,
            instances.creation_admission_for_tests().await.unwrap(),
        )
        .unwrap()
        .join()
        .await
        .unwrap()
        .unwrap();
    let declaration = base64::engine::general_purpose::STANDARD
        .decode(include_str!("../../../../minecraft/tests/fixtures/fml-libraries.base64").trim())
        .unwrap();
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file(
            "cpw/mods/fml/relauncher/CoreFMLLibraries.class",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    archive.write_all(&declaration).unwrap();
    let client = archive.finish().unwrap().into_inner();
    crate::install::queue::tests::install_ready_fixture_with_client(
        &coordinator.installs,
        &version_id,
        client.clone(),
    )
    .await;

    let pin = coordinator.instances.library().admit().unwrap();
    let installed = coordinator
        .installs
        .ready_version(&pin, &version_id)
        .await
        .unwrap();
    crate::install::artifacts::tests::admitted(|workers| installed.revalidate(workers)).unwrap();
    assert!(installed.version().libraries.is_empty());
    let operation = pin.managed_library().unwrap();
    assert!(
        installed
            .prepare_natives(
                &operation,
                root.path(),
                &axial_minecraft::default_environment(),
                None,
                crate::install::vanilla::NativeUse::Launch,
            )
            .await
            .unwrap()
            .is_none()
    );
    let java = root.path().join("probe-java");
    std::fs::write(
        &java,
        format!(
            "#!/bin/sh\nprobe_dir=${{0%/*}}\nif [ \"$#\" -eq 2 ] && [ \"$1\" = '-XshowSettings:properties' ] && [ \"$2\" = '-version' ]; then\n  printf 'java.version = 21.0.3\\nos.arch = {}\\njava.vendor = Eclipse Adoptium\\n' >&2\nelse\n  printf 'unexpected game invocation' > \"$probe_dir/game-started\"\n  exit 1\nfi\n",
            std::env::consts::ARCH,
        ),
    )
    .unwrap();
    assert_eq!(installed.version().java_version.major_version, 21);
    coordinator
        .runtimes
        .select(
            &installed.version().java_version,
            java.to_str().unwrap(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let admitted = coordinator.instances.admit(&instance.id).unwrap();
    admitted.validate_current().unwrap();
    let game = admitted.game_directory().read_projection().unwrap();
    drop(admitted);
    let canary = game.join("lib/user.jar");
    std::fs::create_dir_all(canary.parent().unwrap()).unwrap();
    std::fs::write(&canary, b"unrelated instance library").unwrap();
    let maven = root
        .path()
        .join("libraries/org/ow2/asm/asm-all/4.0/asm-all-4.0.jar");
    std::fs::create_dir_all(maven.parent().unwrap()).unwrap();
    std::fs::write(&maven, b"unrelated Maven artifact").unwrap();
    let names = || {
        let mut names = std::fs::read_dir(&game)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    let before = names();
    let record = coordinator
        .instances
        .registry()
        .get_live(&instance.id)
        .unwrap();
    let request = LaunchRequest {
        instance_id: instance.id.clone(),
        username: None,
        ..request()
    };
    let key = request.intent_key.clone().unwrap();
    let preflight = coordinator.preflight(instance.id.clone()).await;
    let launched = tokio::time::timeout(Duration::from_secs(5), coordinator.launch(request)).await;
    coordinator
        .sessions
        .shutdown(Duration::from_secs(3))
        .await
        .unwrap();
    coordinator
        .tasks
        .shutdown(Duration::from_secs(3))
        .await
        .unwrap();

    assert_eq!(
        launched.expect("the launch request must settle"),
        Err(LaunchError::InstallUnavailable),
        "historical FML input receipts require ordinary Install before game launch"
    );
    assert!(!preflight.launchable);
    assert_eq!(
        preflight.error.unwrap().code,
        LaunchError::InstallUnavailable
    );
    assert!(matches!(
        coordinator.intent(&key).unwrap(),
        Some(LaunchIntentStatus::Rejected { error }) if error.code == LaunchError::InstallUnavailable
    ));
    assert!(coordinator.sessions.snapshots().is_empty());
    assert!(reports.list_recent(10).unwrap().is_empty());
    assert!(!root.path().join("game-started").exists());
    assert!(!root.path().join("libraries/fml").exists());
    assert_eq!(names(), before);
    assert_eq!(std::fs::read_dir(game.join("lib")).unwrap().count(), 1);
    assert_eq!(
        std::fs::read(canary).unwrap(),
        b"unrelated instance library"
    );
    assert_eq!(std::fs::read(maven).unwrap(), b"unrelated Maven artifact");
    assert_eq!(std::fs::read(installed.client_jar()).unwrap(), client);
    assert_eq!(
        coordinator
            .instances
            .registry()
            .get_live(&instance.id)
            .unwrap(),
        record
    );
    crate::install::artifacts::tests::admitted(|workers| installed.revalidate(workers)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_refuses_shared_artifact_drift_during_the_java_probe() {
    for (fail_probe, busy) in [(false, true), (true, true), (false, false), (true, false)] {
        let (root, coordinator, id) = preflight_fixture().await;
        if fail_probe {
            std::fs::write(root.path().join("probe-fail"), b"fail").unwrap();
        }
        let asset = root
            .path()
            .join("assets/log_configs/guardian-version-bundle.xml");
        let original = std::fs::read(&asset).unwrap();
        let waiter = tokio::spawn({
            let coordinator = coordinator.clone();
            let id = id.clone();
            async move { coordinator.preflight(id).await }
        });
        let started = wait_for_preflight_probe(root.path()).await;
        let foreground = busy.then(|| coordinator.admit(&id)).transpose();
        let admitted = foreground.is_ok();
        let changed = std::fs::write(&asset, b"external change");
        let released = std::fs::write(root.path().join("probe-release"), b"release");
        let result = waiter.await;
        drop(foreground);
        let stopped = coordinator
            .tasks
            .shutdown(std::time::Duration::from_secs(3))
            .await;
        assert!(started.is_ok(), "probe did not start");
        assert!(admitted, "foreground admission refused");
        changed.unwrap();
        released.unwrap();
        stopped.unwrap();
        let result = result.unwrap();
        assert!(!result.launchable, "{result:?}");
        assert_eq!(
            result.error.unwrap().code,
            if busy {
                LaunchError::InstanceBusy
            } else {
                LaunchError::InstallUnavailable
            }
        );
        assert_eq!(std::fs::read(&asset).unwrap(), b"external change");
        assert_ne!(original, b"external change");
        assert!(coordinator.sessions.snapshots().is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_projection_reuses_verified_install_but_ordinary_reads_stay_fresh() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
    for _ in 0..2 {
        let result = coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await;
        assert!(result.launchable, "{result:?}");
    }
    assert_eq!(
        coordinator
            .fresh_install_checks
            .load(std::sync::atomic::Ordering::Relaxed),
        1,
        "one exact installed version must be verified once per projection"
    );
    for _ in 0..2 {
        let result = coordinator.preflight(id.clone()).await;
        assert!(result.launchable, "{result:?}");
    }
    assert_eq!(
        coordinator
            .fresh_install_checks
            .load(std::sync::atomic::Ordering::Relaxed),
        3,
        "ordinary preflight must retain fresh exact verification"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn seeded_preflight_refuses_inherited_inputs_and_reselected_generation_before_inspection() {
    for change in ["json", "jar", "generation"] {
        let (root, coordinator, id) = preflight_fixture().await;
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let child = root.path().join("versions/inherited");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(
            child.join("inherited.json"),
            br#"{"id":"inherited","inheritsFrom":"1.20.1","type":"release"}"#,
        )
        .unwrap();
        let library = coordinator.instances.library();
        let pin = library.admit().unwrap();
        let scan = crate::catalog::installed_snapshot(&pin).await.unwrap();
        assert!(
            scan.versions()
                .iter()
                .any(|version| version.id == "inherited"
                    && version.inherits_from == "1.20.1"
                    && version.launchable)
        );
        let mut projection =
            coordinator.preflight_projection(Some(Arc::new(scan)), InventoryBudget::projection());
        if change == "generation" {
            let mut selection = library.begin_switch().unwrap();
            selection.prepare_managed(pin.library_id()).unwrap();
            let after = selection.commit_after_persistence().unwrap();
            assert_ne!(pin.generation(), after);
        } else {
            let path = root.path().join(format!("versions/1.20.1/1.20.1.{change}"));
            let bytes = std::fs::read(&path).unwrap();
            std::fs::rename(&path, root.path().join("original-input")).unwrap();
            std::fs::write(&path, bytes).unwrap();
        }
        let preflight = coordinator
            .preflight_with_projection(id, &mut projection)
            .await;
        let finalized = coordinator.finish_preflight_projection(&projection).await;
        drop((projection, pin));
        coordinator
            .tasks
            .shutdown(std::time::Duration::from_secs(3))
            .await
            .unwrap();

        assert!(!preflight.launchable, "accepted displaced {change}");
        assert_eq!(
            preflight.error.unwrap().code,
            LaunchError::LibraryUnavailable
        );
        assert_eq!(finalized, Err(LaunchError::LibraryUnavailable));
        assert_eq!(
            coordinator
                .fresh_install_checks
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        assert!(coordinator.sessions.snapshots().is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_projection_release_resumes_a_queued_install() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
    assert!(
        coordinator
            .preflight_with_projection(id, &mut projection)
            .await
            .launchable
    );
    assert!(coordinator.tasks.status().is_idle());

    // Queue subscriptions are newer than the completed preflight's wake.
    // Its retained projection is now the only blocker, with no running task.
    let queued = coordinator
        .installs
        .enqueue(crate::install::model::InstallQueueRequest::Vanilla {
            version_id: "queued-after-preflight".into(),
        })
        .await
        .unwrap()
        .started_install
        .unwrap();
    assert_eq!(
        coordinator
            .installs
            .status(&queued.install_id)
            .unwrap()
            .view_model
            .phase_id,
        "queued"
    );
    drop(projection);
    let started = coordinator
        .installs
        .status(&queued.install_id)
        .unwrap()
        .view_model
        .phase_id
        == "starting";
    // Shutdown cancels accepted work before this current-thread worker can poll providers.
    if !started {
        coordinator
            .installs
            .remove(&queued.install_id)
            .await
            .unwrap();
    }
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    coordinator.installs.shutdown_queued().unwrap();
    assert!(
        started,
        "releasing the projection must wake its blocked install queue"
    );
    assert_eq!(
        coordinator
            .installs
            .status(&queued.install_id)
            .unwrap()
            .outcome,
        Some(crate::install::model::InstallOutcome::Cancelled)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_reserves_catalogue_verification_before_inspection_and_publication() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let pin = coordinator.instances.library().admit().unwrap();
    let mut observations = Vec::new();
    for admission in [true, false] {
        let scan = crate::catalog::installed_snapshot(&pin).await.unwrap();
        let mut projection =
            coordinator.preflight_projection(Some(Arc::new(scan)), InventoryBudget::projection());
        projection
            .budget
            .lock()
            .unwrap()
            .reserve_checks(1_000_000 - u64::from(admission))
            .unwrap();
        coordinator
            .fresh_install_checks
            .store(0, std::sync::atomic::Ordering::Relaxed);
        let result = if admission {
            coordinator
                .preflight_with_projection(id.clone(), &mut projection)
                .await
                .error
                .map(|error| error.code)
                .ok_or(())
        } else {
            coordinator
                .finish_preflight_projection(&projection)
                .await
                .err()
                .ok_or(())
        };
        observations.push((
            admission,
            result,
            coordinator
                .fresh_install_checks
                .load(std::sync::atomic::Ordering::Relaxed),
        ));
        drop(projection);
    }
    drop(pin);
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    for (admission, result, inspections) in observations {
        assert_eq!(result, Ok(LaunchError::AtCapacity), "admission={admission}");
        assert_eq!(
            inspections, 0,
            "inspection began before catalogue budget admission"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_projection_rejects_changed_evidence_until_a_fresh_request() {
    for ancestor in [false, true] {
        let (root, coordinator, id) = preflight_fixture().await;
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
        assert!(
            coordinator
                .preflight_with_projection(id.clone(), &mut projection)
                .await
                .launchable
        );
        let directory = root.path().join("versions/1.20.1");
        let jar = directory.join("1.20.1.jar");
        let original = std::fs::read(&jar).unwrap();
        if ancestor {
            std::fs::rename(&directory, root.path().join("old-version")).unwrap();
            std::fs::create_dir(&directory).unwrap();
            for entry in std::fs::read_dir(root.path().join("old-version")).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), directory.join(entry.file_name())).unwrap();
            }
        } else {
            std::fs::write(&jar, b"external drift").unwrap();
        }
        // A row sharing the projection's proof does not rehash per row; the
        // projection refuses publication when its single final check fails.
        coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await;
        assert!(
            coordinator
                .finish_preflight_projection(&projection)
                .await
                .is_err()
        );
        drop(projection);
        let fresh = coordinator.preflight(id.clone()).await;
        if ancestor {
            assert!(fresh.launchable, "{fresh:?}");
        } else {
            assert_eq!(fresh.error.unwrap().code, LaunchError::InstallUnavailable);
            std::fs::write(&jar, original).unwrap();
        }
        let repaired = coordinator.preflight(id).await;
        assert!(repaired.launchable, "{repaired:?}");
        assert_eq!(
            coordinator
                .fresh_install_checks
                .load(std::sync::atomic::Ordering::Relaxed),
            3
        );
    }
}

#[cfg(unix)]
#[test]
fn summary_projection_rejects_repaired_negative_evidence_before_publication() {
    use futures_util::FutureExt;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (root, coordinator, id) = runtime.block_on(preflight_fixture());
    let outcome = runtime.block_on(
        std::panic::AssertUnwindSafe(async {
            std::fs::write(root.path().join("probe-release"), b"release").unwrap();
            let asset = root
                .path()
                .join("assets/log_configs/guardian-version-bundle.xml");
            let original = std::fs::read(&asset).unwrap();
            for missing in [true, false] {
                let healthy = coordinator.preflight(id.clone()).await;
                assert!(healthy.launchable, "{healthy:?}");
                if missing {
                    std::fs::remove_file(&asset).unwrap();
                } else {
                    std::fs::write(&asset, b"size drift").unwrap();
                }
                let mut projection =
                    coordinator.preflight_projection(None, InventoryBudget::projection());
                projection.inspection = Inspection::Summary;
                let earlier = coordinator
                    .preflight_with_projection(id.clone(), &mut projection)
                    .await;
                let unchanged = coordinator.finish_preflight_projection(&projection).await;
                std::fs::write(&asset, &original).unwrap();
                let later = coordinator
                    .preflight_with_projection(id.clone(), &mut projection)
                    .await;
                let final_result = coordinator.finish_preflight_projection(&projection).await;
                drop(projection);
                assert_eq!(earlier.error.unwrap().code, LaunchError::InstallUnavailable);
                assert_eq!(unchanged, Ok(()));
                assert!(later.launchable, "{later:?}");
                assert_eq!(
                    final_result,
                    Err(LaunchError::LibraryUnavailable),
                    "missing={missing}"
                );
            }
        })
        .catch_unwind(),
    );
    let stopped = runtime.block_on(
        coordinator
            .tasks
            .shutdown(std::time::Duration::from_secs(5)),
    );
    if outcome.is_err() || stopped.is_err() {
        let retained = root.keep();
        if stopped.is_err() {
            std::mem::forget((coordinator, runtime));
        }
        eprintln!("negative summary fixture retained: {}", retained.display());
    }
    stopped.unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_projection_rechecks_publication_lane_and_exact_generation() {
    let (root, coordinator, id) = preflight_fixture().await;
    let lane = root.path().join(".axial-publication");
    std::fs::rename(&lane, root.path().join("previous-publication")).unwrap();
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
    assert!(
        coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await
            .launchable
    );
    assert!(!lane.exists(), "first proof must exercise NoLane");
    let library = coordinator.instances.library();
    let pin = library.admit().unwrap();
    let operation = pin.managed_library().unwrap();
    std::fs::rename(root.path().join("previous-publication"), &lane).unwrap();
    let publication =
        axial_minecraft::VersionBundlePublicationGuardForTest::acquire(&operation).unwrap();
    let busy = coordinator
        .preflight_with_projection(id.clone(), &mut projection)
        .await;
    assert_eq!(busy.error.unwrap().code, LaunchError::InstanceBusy);
    assert!(projection.current.is_none());
    drop(publication);
    assert!(
        coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await
            .launchable
    );
    let before = pin.generation();
    let mut change = library.begin_switch().unwrap();
    change.prepare_managed(pin.library_id()).unwrap();
    let after = change.commit_after_persistence().unwrap();
    assert_ne!(before, after);
    drop((operation, pin));
    let reselected = coordinator
        .preflight_with_projection(id.clone(), &mut projection)
        .await;
    assert_eq!(
        reselected.error.unwrap().code,
        LaunchError::LibraryUnavailable
    );
    assert!(
        coordinator
            .finish_preflight_projection(&projection)
            .await
            .is_err()
    );
    drop(projection);
    let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
    let reselected = coordinator
        .preflight_with_projection(id, &mut projection)
        .await;
    assert!(reselected.launchable, "{reselected:?}");
    assert_eq!(
        coordinator
            .fresh_install_checks
            .load(std::sync::atomic::Ordering::Relaxed),
        3
    );
    assert_eq!(
        projection
            .current
            .as_ref()
            .unwrap()
            .inventory
            .pin
            .generation(),
        after
    );
}

#[cfg(unix)]
#[tokio::test]
async fn prepared_launch_does_not_refresh_a_changed_library_scan() {
    use futures_util::FutureExt;
    use std::time::Duration;

    let (root, coordinator, id) = preflight_fixture().await;
    let registry = coordinator.instances.registry();
    let revision = registry.get_live(&id).unwrap().revision;
    registry
        .update(
            &id,
            revision,
            crate::instances::model::InstancePatch {
                auto_optimize: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    let native_retention = Mutex::new(None);
    let mut library_retention = None;
    let mut admitted_retention = None;
    let journey = std::panic::AssertUnwindSafe(async {
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let admitted = coordinator.admit(&id).unwrap();
        admitted_retention = Some(admitted.clone());
        let libraries = Arc::new(super::super::libraries::Retention::new(
            admitted.game_directory().clone(),
        ));
        library_retention = Some(libraries.clone());
        let versions = admitted
            .generation()
            .directory()
            .unwrap()
            .open_directory(&axial_fs::LeafName::new("versions").unwrap())
            .unwrap();
        let cancellation = CancellationToken::new();
        let mut request = request();
        request.instance_id = id.clone();
        request.username = None;
        let prepared = coordinator
            .prepare(
                admitted,
                &request,
                &cancellation,
                &native_retention,
                libraries.clone(),
                super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
            )
            .await
            .unwrap();
        let selection = prepared
            .stages()
            .iter()
            .find(|stage| stage.stage == "runtime_selection")
            .unwrap();
        assert_eq!(selection.fallback_reason.as_deref(), Some("disabled"));
        // A custom Java path is probed once, after the verified version names its requirement.
        let stages = prepared
            .stages()
            .iter()
            .map(|stage| stage.stage.as_str())
            .collect::<Vec<_>>();
        for stage in [
            "admission",
            "capture",
            "installation",
            "game_libraries",
            "java_discovery",
            "delivery",
            "plan",
            "session",
        ] {
            assert!(stages.contains(&stage), "{stage}: {stages:?}");
        }
        assert!(!stages.contains(&"java_early"));
        assert_eq!(
            coordinator
                .runtimes
                .probes
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        let command = prepared.validated_command();
        assert!(command.delivery.is_none());
        let super::super::delivery::Execution {
            backend,
            program,
            args,
        } = super::super::delivery::select(command.delivery.as_ref(), command.args());
        assert!(program.is_none());
        assert_eq!(backend, "original");
        assert_eq!(args.as_ref(), command.args());
        assert!(!args.iter().any(|arg| {
            [
                "-Dfabric.addMods=",
                "-Dloader.addMods=",
                "-Djna.nounpack=",
                "-Dorg.lwjgl.librarypath=",
                "-Dorg.lwjgl.util.NoHashChecks",
                "-javaagent:",
            ]
            .iter()
            .any(|key| arg.starts_with(key))
        }));
        // The Automatic heap in the actual command is the one recorded and
        // reserved for this session.
        let xmx = prepared
            .validated_command()
            .args()
            .iter()
            .find_map(|arg| {
                arg.strip_prefix("-Xmx")?
                    .strip_suffix('M')?
                    .parse::<i32>()
                    .ok()
            })
            .unwrap();
        assert_eq!(prepared.scenario().requested_memory_mb, Some(xmx));
        assert_eq!(prepared.reserved_heap_mib(), xmx as u64);
        let initial = super::super::prepare::tests::validate_before_spawn(&prepared).await;
        let revision_before = versions.revision().unwrap();
        let observe_changed_revision = || async {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let revision = versions.revision().unwrap();
                    if revision != revision_before {
                        break revision;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
        };
        let target_files = ["json", "jar"].map(|extension| {
            root.path()
                .join(format!("versions/1.20.1/1.20.1.{extension}"))
        });
        let read_target = || {
            target_files
                .iter()
                .map(|path| std::fs::read(path).unwrap())
                .collect::<Vec<_>>()
        };
        let target_before = read_target();
        // This is an external library entry, not another managed installation.
        let external = root.path().join("versions/external-degraded-entry");
        let absent_before = std::fs::symlink_metadata(&external)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        std::fs::create_dir(&external).unwrap();
        let metadata = external.join("external-degraded-entry.json");
        std::fs::write(&metadata, b"{not valid external version metadata\n").unwrap();
        let revision_changed = observe_changed_revision().await;
        let target_changed = read_target();
        let command_changed = super::super::prepare::tests::revalidate_command(&prepared).await;
        let changed = super::super::prepare::tests::validate_before_spawn(&prepared).await;

        std::fs::remove_file(&metadata).unwrap();
        std::fs::remove_dir(&external).unwrap();
        let revision_restored = observe_changed_revision().await;
        let target_restored = read_target();
        let command_restored = super::super::prepare::tests::revalidate_command(&prepared).await;
        let restored_old = super::super::prepare::tests::validate_before_spawn(&prepared).await;
        let natives = native_retention.lock().unwrap().clone();
        if !super::super::prepare::try_settle_natives(natives).await {
            return Err("original native preparation did not settle");
        }
        super::super::libraries::settle(libraries.clone()).await;
        drop(prepared);
        drop(admitted_retention.take());

        let admitted = coordinator.admit(&id).unwrap();
        admitted_retention = Some(admitted.clone());
        let fresh = coordinator
            .prepare(
                admitted,
                &request,
                &cancellation,
                &native_retention,
                libraries,
                super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
            )
            .await
            .unwrap();
        let restored_fresh = super::super::prepare::tests::validate_before_spawn(&fresh).await;
        let target_fresh = read_target();
        drop(fresh);
        Ok(move || {
            assert!(absent_before);
            assert!(
                std::fs::symlink_metadata(external)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            );
            assert_ne!(revision_changed.unwrap(), revision_before);
            assert_ne!(revision_restored.unwrap(), revision_before);
            for observed in [target_changed, target_restored, target_fresh] {
                assert_eq!(observed, target_before);
            }
            for (path, bytes) in target_files.into_iter().zip(target_before) {
                assert_eq!(std::fs::read(path).unwrap(), bytes);
            }
            assert_eq!(initial, Ok(()));
            assert!(
                command_changed.is_ok(),
                "target command changed with external entry"
            );
            assert!(
                command_restored.is_ok(),
                "target command changed after restoration"
            );
            assert_eq!(changed, Err(LaunchError::PlanRejected));
            assert_eq!(restored_old, Err(LaunchError::PlanRejected));
            assert_eq!(restored_fresh, Ok(()));
        })
    })
    .catch_unwind()
    .await;
    let released = std::fs::write(root.path().join("probe-release"), b"release");
    let natives = native_retention
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let native_cleanup =
        std::panic::AssertUnwindSafe(super::super::prepare::try_settle_natives(natives))
            .catch_unwind()
            .await;
    let library_cleanup = std::panic::AssertUnwindSafe(async {
        if let Some(retained) = library_retention {
            super::super::libraries::settle(retained).await;
        }
    })
    .catch_unwind()
    .await;
    drop(admitted_retention);
    let sessions =
        std::panic::AssertUnwindSafe(coordinator.sessions.shutdown(Duration::from_secs(3)))
            .catch_unwind()
            .await;
    let tasks = std::panic::AssertUnwindSafe(coordinator.tasks.shutdown(Duration::from_secs(3)))
        .catch_unwind()
        .await;
    let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(released.is_ok());
        assert!(
            matches!(native_cleanup, Ok(true)),
            "native effects did not settle"
        );
        assert!(
            library_cleanup.is_ok(),
            "game-library effects did not settle"
        );
        assert!(matches!(sessions, Ok(Ok(()))), "sessions did not join");
        assert!(matches!(tasks, Ok(Ok(()))), "tasks did not join");
        assert!(coordinator.tasks.status().is_idle());
        match journey {
            Ok(Ok(verify)) => verify(),
            Ok(Err(message)) => panic!("{message}"),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }));
    if let Err(panic) = verification {
        eprintln!("Retained prepared scan fixture: {}", root.keep().display());
        std::panic::resume_unwind(panic);
    }
}

#[cfg(unix)]
#[test]
fn account_change_during_install_readiness_rejects_the_captured_launch() {
    use std::future::Future;
    use std::task::Poll;
    use std::time::Duration;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (root, coordinator, id) = preflight_fixture().await;
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let admitted = coordinator.admit(&id).unwrap();
        let native_retention = Mutex::new(None);
        let library_retention = Arc::new(super::super::libraries::Retention::new(
            admitted.game_directory().clone(),
        ));
        let cancellation = CancellationToken::new();
        let mut request = request();
        request.instance_id = id;
        request.username = None;
        let telemetry = super::super::session::LaunchAttemptTelemetry::started(None, "vanilla");

        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = entered.send(());
            released.recv_timeout(Duration::from_secs(5))
        });
        let started = started.await;
        let preparation = coordinator.prepare(
            admitted,
            &request,
            &cancellation,
            &native_retention,
            library_retention.clone(),
            telemetry,
        );
        tokio::pin!(preparation);
        // Poll the actual owner once: ready_version cannot finish while
        // its only blocking worker is held. No timing sleep selects this window.
        let first =
            std::future::poll_fn(|context| Poll::Ready(preparation.as_mut().poll(context))).await;
        let was_pending = first.is_pending();
        let changed = coordinator.accounts.create_offline_with_preconditions(
            "Elsewhere",
            crate::accounts::model::AccountPreconditions::default(),
        );
        let released = release.send(());
        let blocker = blocker.await;
        let result = match first {
            Poll::Pending => preparation.await,
            Poll::Ready(result) => result,
        };
        let result = match result {
            Ok(prepared) => {
                super::super::prepare::settle_natives(prepared.natives()).await;
                drop(prepared);
                Ok(())
            }
            Err(error) => Err(error),
        };
        super::super::libraries::settle(library_retention).await;
        let sessions = coordinator.sessions.shutdown(Duration::from_secs(3)).await;
        let tasks = coordinator.tasks.shutdown(Duration::from_secs(3)).await;

        assert!(
            started.is_ok() && was_pending,
            "preparation did not await installation readiness"
        );
        changed.unwrap();
        released.unwrap();
        blocker.unwrap().unwrap();
        sessions.unwrap();
        tasks.unwrap();
        assert_eq!(result, Err(LaunchError::AccountChanged));
    });
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_probe_does_not_reserve_the_foreground_launch_target() {
    let (root, coordinator, id) = preflight_fixture().await;
    let waiter = tokio::spawn({
        let coordinator = coordinator.clone();
        let id = id.clone();
        async move { coordinator.preflight(id).await }
    });
    let started = wait_for_preflight_probe(root.path()).await;
    let read = coordinator.instances.admit_read(&id).unwrap();
    let check = coordinator.validate_preflight_target(&read).unwrap();
    let foreground = coordinator.admit(&id);
    let accepted = foreground.is_ok();
    let refusal = foreground.err();
    let stale = !check.current();
    drop(check);
    let pin = coordinator.instances.library().admit().unwrap();
    let operation = pin.managed_library().unwrap();
    let artifact = crate::install::queue::library_artifact(&pin.library_id().to_string());
    let artifact_blocked = coordinator
        .instances
        .exclusions()
        .try_acquire(std::iter::empty::<String>(), [artifact.clone()])
        .is_err();
    let publication_blocked =
        axial_minecraft::VersionBundlePublicationGuardForTest::acquire(&operation).is_err();
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let result = waiter.await.unwrap();
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    assert!(
        started.is_ok(),
        "preflight did not reach its owned Java probe: {result:?}"
    );
    assert!(
        accepted,
        "foreground launch admission was blocked by preflight: {refusal:?}"
    );
    assert!(result.launchable, "{result:?}");
    assert!(stale && artifact_blocked && publication_blocked);
    assert!(
        coordinator
            .instances
            .exclusions()
            .try_acquire(std::iter::empty::<String>(), [artifact])
            .is_ok()
    );
    assert!(axial_minecraft::VersionBundlePublicationGuardForTest::acquire(&operation).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_rechecks_captured_inputs_even_when_the_probe_fails() {
    use crate::instances::model::InstancePatch;

    for (change, fail_probe, expected) in [
        ("instance", false, Some(LaunchError::InstanceChanged)),
        ("instance", true, Some(LaunchError::InstanceChanged)),
        ("global", true, Some(LaunchError::SettingsChanged)),
        ("account", true, Some(LaunchError::AccountChanged)),
        ("absent_account", false, Some(LaunchError::AccountChanged)),
        ("absent_account", true, Some(LaunchError::AccountChanged)),
        ("foreground", false, Some(LaunchError::InstanceBusy)),
        ("foreground", true, Some(LaunchError::InstanceBusy)),
        ("generation", false, Some(LaunchError::LibraryUnavailable)),
        (
            "capacity_foreground",
            false,
            Some(LaunchError::InstanceBusy),
        ),
        ("display", false, None),
        (
            "none",
            true,
            Some(LaunchError::RuntimeFailure(JavaDiscoveryError::Failed)),
        ),
    ] {
        let (root, coordinator, id) = preflight_fixture().await;
        if change == "absent_account" {
            let account = coordinator.accounts.capture_selected().unwrap();
            coordinator.accounts.remove(account.account_id()).unwrap();
        }
        let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
        projection.finalize_scan = change == "capacity_foreground";
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let first = coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await;
        assert!(first.launchable, "{change}: {first:?}");
        std::fs::remove_file(root.path().join("probe-release")).unwrap();
        std::fs::remove_file(root.path().join("probe-started")).unwrap();
        // The library proof stays shared; observe the runtime again so a live
        // probe owns this row.
        projection.runtimes = Default::default();
        if fail_probe {
            std::fs::write(root.path().join("probe-fail"), b"fail").unwrap();
        }
        let budget = projection.budget.clone();
        let waiter = tokio::spawn({
            let coordinator = coordinator.clone();
            let id = id.clone();
            async move {
                coordinator
                    .preflight_with_projection(id, &mut projection)
                    .await
            }
        });
        let started = wait_for_preflight_probe(root.path()).await;
        let mut foreground = None;
        let changed = (|| -> Result<(), LaunchError> {
            match change {
                "instance" | "display" => {
                    let admitted = coordinator.admit(&id)?;
                    if change == "display" {
                        admitted
                            .record_successful_launch("2026-09-27T10:00:00.000Z")
                            .map_err(instance_error)?;
                    }
                    let record = coordinator
                        .instances
                        .registry()
                        .get_live(&id)
                        .map_err(instance_error)?;
                    let patch = if change == "instance" {
                        InstancePatch {
                            max_memory_mb: Some(8192),
                            ..Default::default()
                        }
                    } else {
                        InstancePatch {
                            name: Some("Renamed during probe".into()),
                            ..Default::default()
                        }
                    };
                    coordinator
                        .instances
                        .registry()
                        .update(&id, record.revision, patch)
                        .map_err(instance_error)?;
                }
                "global" => {
                    let revision = coordinator
                        .settings
                        .current()
                        .map_err(|_| LaunchError::SettingsChanged)?
                        .revision;
                    coordinator
                        .settings
                        .update(
                            serde_json::from_value(serde_json::json!({
                                "expected_revision":revision, "max_memory_mb":8192,
                            }))
                            .unwrap(),
                        )
                        .map_err(|_| LaunchError::SettingsChanged)?;
                }
                "account" | "absent_account" => {
                    let changed = coordinator
                        .accounts
                        .create_offline_with_preconditions(
                            "Elsewhere",
                            crate::accounts::model::AccountPreconditions::default(),
                        )
                        .map_err(|_| LaunchError::AccountChanged)?;
                    if change == "absent_account" {
                        coordinator
                            .accounts
                            .remove(changed.active_account_id.as_ref().unwrap().as_str())
                            .map_err(|_| LaunchError::AccountChanged)?;
                    }
                }
                "foreground" => foreground = Some(coordinator.admit(&id)?),
                "capacity_foreground" => {
                    foreground = Some(coordinator.admit(&id)?);
                    let mut budget = budget.lock().unwrap();
                    *budget = InventoryBudget::projection();
                    budget
                        .reserve_checks(1_000_000)
                        .map_err(install_read_error)?;
                }
                "generation" => {
                    let library = coordinator.instances.library();
                    let pin = library
                        .admit()
                        .map_err(|_| LaunchError::LibraryUnavailable)?;
                    let mut change = library
                        .begin_switch()
                        .map_err(|_| LaunchError::LibraryUnavailable)?;
                    change
                        .prepare_managed(pin.library_id())
                        .map_err(|_| LaunchError::LibraryUnavailable)?;
                    change
                        .commit_after_persistence()
                        .map_err(|_| LaunchError::LibraryUnavailable)?;
                }
                "none" => {}
                _ => unreachable!(),
            }
            Ok(())
        })();
        let released = std::fs::write(root.path().join("probe-release"), b"release");
        let result = waiter.await;
        drop(foreground);
        let stopped = coordinator
            .tasks
            .shutdown(std::time::Duration::from_secs(3))
            .await;
        assert!(started.is_ok(), "{change}: probe did not start");
        assert!(changed.is_ok(), "{change}: {changed:?}");
        released.unwrap();
        stopped.unwrap();
        let result = result.unwrap();
        assert_eq!(result.error.map(|error| error.code), expected, "{change}");
        assert_eq!(result.launchable, expected.is_none(), "{change}");
        assert_eq!(
            coordinator
                .fresh_install_checks
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_waiter_loss_retains_artifacts_until_the_probe_is_reaped() {
    let (root, coordinator, id) = preflight_fixture().await;
    let mut projection = coordinator.preflight_projection(None, InventoryBudget::projection());
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    assert!(
        coordinator
            .preflight_with_projection(id.clone(), &mut projection)
            .await
            .launchable
    );
    std::fs::remove_file(root.path().join("probe-release")).unwrap();
    std::fs::remove_file(root.path().join("probe-started")).unwrap();
    // The library proof stays shared; observe the runtime again so a live
    // probe owns this row.
    projection.runtimes = Default::default();
    let waiter = tokio::spawn({
        let coordinator = coordinator.clone();
        let id = id.clone();
        async move {
            coordinator
                .preflight_with_projection(id, &mut projection)
                .await
        }
    });
    let started = wait_for_preflight_probe(root.path()).await;
    let pid = started.as_ref().ok().copied();
    waiter.abort();
    let cancelled = waiter.await.is_err_and(|error| error.is_cancelled());
    let retained = !coordinator.tasks.status().is_idle();
    let foreground_available = coordinator.admit(&id).is_ok();
    let pin = coordinator.instances.library().admit().unwrap();
    let artifact = crate::install::queue::library_artifact(&pin.library_id().to_string());
    let artifact_blocked = coordinator
        .instances
        .exclusions()
        .try_acquire(std::iter::empty::<String>(), [artifact.clone()])
        .is_err();
    let close = coordinator.tasks.try_close_idle();
    let joined_early = coordinator.tasks.shutdown_receipt().is_some();
    let stopped = coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await;
    // Release even on a shutdown regression before making assertions.
    let released = std::fs::write(root.path().join("probe-release"), b"release");
    let drained = coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await;
    let reap_observation = pid.map(|pid| {
        // The PID is emitted by this test's retained diagnostic child.
        let result = unsafe { libc::kill(pid, 0) };
        (result, std::io::Error::last_os_error().raw_os_error())
    });
    assert!(started.is_ok() && cancelled && retained);
    assert!(!joined_early);
    close.unwrap();
    assert!(foreground_available && artifact_blocked);
    released.unwrap();
    stopped.unwrap();
    drained.unwrap();
    assert_eq!(
        reap_observation,
        Some((-1, Some(libc::ESRCH))),
        "PID {pid:?}"
    );
    assert!(coordinator.tasks.status().is_idle());
    assert_eq!(
        coordinator
            .fresh_install_checks
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(
        coordinator
            .instances
            .exclusions()
            .try_acquire(std::iter::empty::<String>(), [artifact])
            .is_ok()
    );
}

#[test]
fn profile_commit_can_advance_revision_but_cannot_replace_the_selected_login() {
    use crate::accounts::{microsoft::MinecraftProfile, model::MicrosoftIdentity};
    let accounts = AccountDirectory::new(Arc::new(
        crate::storage::MetadataStore::in_memory().unwrap(),
    ))
    .unwrap();
    let profile_id = uuid::Uuid::new_v4().simple().to_string();
    let mut identity = MicrosoftIdentity {
        owns_minecraft_java: true,
        login_id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile_id.clone(),
        display_name: "PlayerOne".into(),
        credential_revision: 1,
        profile: MinecraftProfile {
            id: profile_id,
            name: "PlayerOne".into(),
            skins: vec![],
            capes: vec![],
        },
    };
    let before = accounts
        .commit_microsoft(accounts.selection_revision().unwrap(), identity.clone())
        .unwrap();
    identity.profile.name = "PlayerTwo".into();
    identity.display_name = "PlayerTwo".into();
    accounts
        .refresh_account_microsoft(&before, identity.clone())
        .unwrap();
    let after = capture_after_profile(&accounts, &before).unwrap();
    assert!(after.selection_revision() > before.selection_revision());
    assert_eq!(after.display_name(), "PlayerTwo");
    accounts
        .create_offline_with_preconditions(
            "Elsewhere",
            crate::accounts::model::AccountPreconditions::default(),
        )
        .unwrap();
    assert!(matches!(
        capture_after_profile(&accounts, &after),
        Err(LaunchError::AccountChanged)
    ));
    accounts.select(after.account_id()).unwrap();
    identity.login_id = uuid::Uuid::new_v4().to_string();
    identity.credential_revision = 2;
    accounts
        .commit_microsoft(accounts.selection_revision().unwrap(), identity)
        .unwrap();
    assert!(matches!(
        capture_after_profile(&accounts, &after),
        Err(LaunchError::AccountChanged)
    ));
}

pub(super) fn request() -> LaunchRequest {
    LaunchRequest {
        instance_id: InstanceId::new(),
        quick_play: None,
        version_id: None,
        username: Some("Player".into()),
        max_memory_mb: None,
        min_memory_mb: None,
        client_started_at_ms: None,
        intent_key: Some(uuid::Uuid::new_v4().to_string()),
    }
}

pub(super) fn binding(request: &LaunchRequest) -> IntentBinding {
    IntentBinding {
        version: 1,
        library_id: uuid::Uuid::new_v4().to_string(),
        library_root: [1; 32],
        application_root: [2; 32],
        directory_name: request.instance_id.to_string(),
        directory_receipt: format!("axial-dir-v1:{}:{}", "01".repeat(32), "02".repeat(32)),
    }
}

#[test]
fn intent_retry_retains_rejection_and_cannot_change_target() {
    let intents = LaunchIntents::new(2);
    let mut request = request();
    request.version_id = Some("1.20.1".into());
    let ReservedIntent::New { key, .. } = intents.reserve(&request).unwrap() else {
        panic!()
    };
    intents.settle(&key, Err(LaunchError::AccountUnavailable));
    let ReservedIntent::Existing(receiver) = intents.reserve(&request).unwrap() else {
        panic!()
    };
    assert!(matches!(
        *receiver.borrow(),
        LaunchIntentStatus::Rejected { .. }
    ));
    let mut different = request.clone();
    different.quick_play = Some(crate::launch::QuickPlay::Server {
        address: "localhost:25565".into(),
    });
    assert!(matches!(
        intents.reserve(&different),
        Err(LaunchError::IntentConflict)
    ));
    different.quick_play = None;
    different.instance_id = InstanceId::new();
    assert!(matches!(
        intents.reserve(&different),
        Err(LaunchError::IntentConflict)
    ));
}

pub(super) fn durable_intents(storage: Arc<MetadataStore>) -> LaunchIntents {
    storage.migrate(&[INTENT_MIGRATION]).unwrap();
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    LaunchIntents::with_storage(storage, reports, 8).unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn replaced_game_library_settles_accepted_session_without_spawning() {
    use super::super::{
        libraries,
        outcome::SessionExitReason,
        prepare::tests::{attach_game_libraries, fixture},
        session::SessionPhase,
    };
    use axial_minecraft::portable_path::PortableRelativePath;
    use std::time::Duration;

    let (root, mut prepared, application) = fixture().await;
    let source_path = root.path().join("libraries/fml/source.jar");
    std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
    std::fs::write(&source_path, b"abc").unwrap();
    let source = prepared
        .instance()
        .generation()
        .managed_library()
        .unwrap()
        .observe_file(&PortableRelativePath::new_exact("libraries/fml/source.jar").unwrap())
        .unwrap()
        .unwrap();
    let game = prepared.instance().game_directory().clone();
    let game_path = game.read_projection().unwrap();
    attach_game_libraries(
        &mut prepared,
        libraries::tests::prepare_abc_copy(game, source),
    );
    super::super::prepare::tests::validate_before_spawn(&prepared)
        .await
        .unwrap();

    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    let mut request = request();
    request.instance_id = prepared.instance_id().clone();
    request.username = None;
    let ReservedIntent::New {
        key, session_id, ..
    } = intents.reserve(&request).unwrap()
    else {
        panic!("fresh launch intent");
    };
    let acceptance = intents
        .accept(&key, prepared.intent_binding(&application).unwrap())
        .unwrap();
    let target = game_path.join("lib/required.jar");
    let preserved = game_path.join("lib/preserved.jar");
    std::fs::rename(&target, &preserved).unwrap();
    std::fs::write(&target, b"abc").unwrap();
    assert!(matches!(
        super::super::prepare::tests::revalidate_command(&prepared).await,
        Err(super::super::model::LaunchPlanError::ArtifactChanged)
    ));

    let tasks = TaskOwner::new(2).unwrap();
    let sessions = SessionManager::with_reports(tasks.clone(), intents.reports.clone().unwrap());
    let started = sessions.start_reserved(prepared, session_id.clone(), acceptance.clone());
    if let Ok(snapshot) = &started {
        intents.settle(&key, Ok(snapshot.clone()));
    }
    let terminal = if let Some(mut changes) = sessions.subscribe_by_session_id(&session_id) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = changes.borrow_and_update().clone();
                if snapshot.phase == SessionPhase::Exited {
                    return Some(snapshot);
                }
                if changes.changed().await.is_err() {
                    return None;
                }
            }
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let session_shutdown = sessions.shutdown(Duration::from_secs(5)).await;
    let task_shutdown = tasks.shutdown(Duration::from_secs(5)).await;

    session_shutdown.unwrap();
    task_shutdown.unwrap();
    assert_eq!(started.unwrap().phase, SessionPhase::Starting);
    let terminal = terminal.expect("input refusal settles before shutdown requests Stop");
    assert_eq!(
        terminal.outcome.unwrap().reason,
        SessionExitReason::SpawnFailed
    );
    assert_eq!(terminal.exit_code, None);
    assert_eq!(terminal.pid, None);
    assert!(!terminal.boot_observed && !terminal.process_alive && !terminal.stop_allowed);
    assert!(terminal.tree_settled && terminal.output_drained);
    assert!(sessions.logs_by_session_id(&session_id).unwrap().is_empty());
    let bytes: Vec<u8> = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                [&key],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    let observation = decode_settlement(&acceptance.record, &acceptance.payload, &bytes).unwrap();
    assert_eq!(
        serde_json::to_value(observation).unwrap()["process"],
        serde_json::json!({"kind":"no_child","stopped":false})
    );
    assert!(terminal_ack(&storage, &key));
    for path in [&source_path, &target, &preserved] {
        assert_eq!(std::fs::read(path).unwrap(), b"abc");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pre_spawn_proof_waits_for_library_scratch_without_spawning() {
    use super::super::{
        libraries,
        prepare::tests::{attach_game_libraries, fixture, managed_fixture},
        session::{SessionPhase, SessionSnapshot},
    };
    use axial_minecraft::portable_path::PortableRelativePath;
    use axial_resource::{PhysicalWorkClass, process_physical_work};
    use std::time::Duration;

    if !crate::install::artifacts::tests::preparation_child(
        "launch::coordinator::tests::pre_spawn_proof_waits_for_library_scratch_without_spawning",
    )
    .await
    {
        return;
    }
    let work = process_physical_work();
    let idle = work.snapshot(PhysicalWorkClass::Foreground);
    let mut outcomes = Vec::new();
    let mut fixtures = Vec::new();
    for (release, change_managed) in [(false, false), (true, false), (true, true)] {
        let (root, mut prepared, application) = if change_managed {
            managed_fixture().await
        } else {
            fixture().await
        };
        let managed = prepared
            .instance()
            .game_directory()
            .read_projection()
            .unwrap()
            .join("mods/current.jar");
        let source_path = root.path().join("libraries/fml/source.jar");
        std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        std::fs::write(&source_path, b"abc").unwrap();
        let source = prepared
            .instance()
            .generation()
            .managed_library()
            .unwrap()
            .observe_file(&PortableRelativePath::new_exact("libraries/fml/source.jar").unwrap())
            .unwrap()
            .unwrap();
        let game = prepared.instance().game_directory().clone();
        attach_game_libraries(
            &mut prepared,
            libraries::tests::prepare_abc_copy(game, source),
        );
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        let intents = durable_intents(storage.clone());
        let mut request = request();
        request.instance_id = prepared.instance_id().clone();
        request.username = None;
        let ReservedIntent::New {
            key, session_id, ..
        } = intents.reserve(&request).unwrap()
        else {
            panic!("fresh launch intent");
        };
        let acceptance = intents
            .accept(&key, prepared.intent_binding(&application).unwrap())
            .unwrap();
        // The command's library proof needs scratch that is held elsewhere;
        // composition proofs request none.
        let available = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let mut scratch = Some(work.try_reserve_scratch(available).unwrap());

        let tasks = TaskOwner::new(2).unwrap();
        let sessions =
            SessionManager::with_reports(tasks.clone(), intents.reports.clone().unwrap());
        let started = sessions
            .start_reserved(prepared, session_id.clone(), acceptance.clone())
            .unwrap();
        intents.settle(&key, Ok(started.clone()));
        let mut changes = sessions.subscribe_by_session_id(&session_id).unwrap();
        let until = |done: fn(&SessionSnapshot) -> bool,
                     changes: &mut watch::Receiver<SessionSnapshot>| {
            let mut changes = changes.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(5), async move {
                    loop {
                        let snapshot = changes.borrow_and_update().clone();
                        if done(&snapshot) {
                            return Some(snapshot);
                        }
                        if changes.changed().await.is_err() {
                            return None;
                        }
                    }
                })
                .await
                .ok()
                .flatten()
            }
        };
        let waiting = tokio::time::timeout(
            Duration::from_millis(300),
            until(
                |snapshot| snapshot.pid.is_some() || snapshot.phase != SessionPhase::Starting,
                &mut changes,
            ),
        )
        .await;
        let current = sessions.snapshot_by_session_id(&session_id).unwrap();
        let managed_change = if change_managed {
            std::fs::write(&managed, b"changed while spawn admission waited")
        } else {
            Ok(())
        };
        let spawned = if release {
            drop(scratch.take());
            until(
                |snapshot| snapshot.pid.is_some() || snapshot.phase == SessionPhase::Exited,
                &mut changes,
            )
            .await
        } else {
            sessions.stop_by_session_id(&session_id).unwrap();
            None
        };
        let terminal = until(
            |snapshot| snapshot.phase == SessionPhase::Exited,
            &mut changes,
        );
        let session_shutdown = sessions.shutdown(Duration::from_secs(5)).await;
        let terminal = terminal.await;
        let task_shutdown = tasks.shutdown(Duration::from_secs(5)).await;
        drop(scratch);
        let bytes: Vec<u8> = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                    [&key],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        let observation = serde_json::to_value(
            decode_settlement(&acceptance.record, &acceptance.payload, &bytes).unwrap(),
        )
        .unwrap();
        outcomes.push((
            release,
            waiting.is_err(),
            (current.phase, current.pid),
            spawned.map(|snapshot| snapshot.pid.is_some()),
            terminal.map(|snapshot| {
                (
                    snapshot.pid.is_some(),
                    snapshot.process_alive,
                    snapshot.tree_settled,
                    snapshot.output_drained,
                )
            }),
            observation["process"]["kind"].clone(),
            observation["process"]["stopped"].clone(),
            session_shutdown.is_ok() && task_shutdown.is_ok(),
            terminal_ack(&storage, &key),
            managed_change,
        ));
        fixtures.push(root.keep());
    }
    let settled = work.snapshot(PhysicalWorkClass::Foreground);
    eprintln!("pre-spawn diagnostic fixtures: {fixtures:?}");

    // Held scratch keeps the accepted session waiting with no process: Stop
    // settles it without a child, and releasing the scratch spawns the game,
    // whose owner then stops it and joins its tree and output.
    let (stopped, released, changed) = (&outcomes[0], &outcomes[1], &outcomes[2]);
    assert!(stopped.1, "no process appears while proof scratch is held");
    assert_eq!(stopped.2, (SessionPhase::Starting, None));
    assert_eq!(stopped.4, Some((false, false, true, true)));
    assert_eq!(stopped.5, serde_json::json!("no_child"));
    assert_eq!(stopped.6, serde_json::json!(true));
    assert!(stopped.7 && stopped.8);
    assert!(released.1, "no process appears while proof scratch is held");
    assert_eq!(released.2, (SessionPhase::Starting, None));
    assert_eq!(released.3, Some(true));
    assert_eq!(released.4, Some((true, false, true, true)));
    assert_ne!(released.5, serde_json::json!("no_child"));
    assert!(released.7 && released.8);
    assert!(changed.1, "the managed fixture reaches the admission wait");
    assert_eq!(changed.2, (SessionPhase::Starting, None));
    assert_eq!(changed.3, Some(false));
    assert_eq!(changed.4, Some((false, false, true, true)));
    assert_eq!(changed.5, serde_json::json!("no_child"));
    assert_eq!(changed.6, serde_json::json!(false));
    assert!(changed.7 && changed.8);
    assert!(changed.9.is_ok());
    assert_eq!(settled, idle);
    for fixture in fixtures {
        std::fs::remove_dir_all(fixture).unwrap();
    }
}

fn refuse_reports(storage: &MetadataStore) {
    storage.transaction(|tx| -> Result<(), StorageError> {
        tx.execute_batch("CREATE TRIGGER refuse_report BEFORE INSERT ON launch_reports BEGIN SELECT RAISE(ABORT,'unavailable'); END;")?;
        Ok(())
    }).unwrap();
}

async fn observed_fixture(
    intents: LaunchIntents,
) -> (
    LaunchIntents,
    LaunchRequest,
    AcceptedIntent,
    SessionSnapshot,
    super::super::reports::LaunchProofRecord,
) {
    let request = request();
    let ReservedIntent::New {
        key, session_id, ..
    } = intents.reserve(&request).unwrap()
    else {
        panic!()
    };
    let acceptance = intents.accept(&key, binding(&request)).unwrap();
    refuse_reports(intents.storage.as_ref().unwrap());
    let (session, report) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::super::session::finish_unstarted_for_test(
            acceptance.clone(),
            session_id,
            request.instance_id.clone(),
            "1.21.1".into(),
            intents.reports.clone().unwrap(),
            true,
        ),
    )
    .await
    .expect("report failure must not retain settled owner");
    (intents, request, acceptance, session, report.unwrap())
}

#[tokio::test]
async fn observed_settlement_survives_report_failure_and_disk_reopen() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("metadata.sqlite");
    let storage = Arc::new(MetadataStore::open(&path).unwrap());
    let (intents, request, acceptance, session, _) =
        observed_fixture(durable_intents(storage.clone())).await;
    let key = request.intent_key.as_deref().unwrap();
    assert_eq!(session.phase, super::super::session::SessionPhase::Exited);
    assert!(
        session.tree_settled
            && session.output_drained
            && !session.process_alive
            && !session.stop_allowed
    );
    assert_eq!(
        session.notice.as_ref().unwrap().tone,
        crate::public::Tone::Warn
    );
    assert!(
        session
            .notice
            .as_ref()
            .unwrap()
            .message
            .contains("report is unavailable")
    );
    assert!(
        intents
            .reports
            .as_ref()
            .unwrap()
            .get(&session.session_id)
            .unwrap()
            .is_none()
    );
    assert!(!terminal_ack(&storage, key));
    let evidence_bytes: usize = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT length(payload)+length(settlement) FROM launch_intents WHERE intent_key=?1",
                [key],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    for (rows, bytes) in [(0, 0), (0, evidence_bytes), (1, evidence_bytes - 1)] {
        assert!(matches!(
            intents.interrupted_records_with_limits(rows, bytes),
            Err(LaunchError::AtCapacity)
        ));
    }
    assert!(
        intents
            .interrupted_records_with_limits(1, evidence_bytes)
            .unwrap()
            .is_empty()
    );
    assert!(
        matches!(intents.snapshot(key).unwrap(), Some(LaunchIntentStatus::Accepted { session }) if session.view_model.terminal)
    );
    drop((intents, acceptance, storage));
    let reopened = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
    let Some(LaunchIntentStatus::Accepted { session: restored }) = reopened.snapshot(key).unwrap()
    else {
        panic!()
    };
    assert_eq!(restored.session_id, session.session_id);
    assert_eq!(restored.launched_at, session.launched_at);
    assert_eq!(restored.outcome, session.outcome);
    assert_eq!(restored.notice, session.notice);
    assert!(matches!(
        reopened.reserve(&request).unwrap(),
        ReservedIntent::Existing(_)
    ));
    // Another accepted attempt still requires recovery; terminal evidence is
    // never a library-wide waiver of unrelated obligations.
    let other = self::request();
    reopened.reserve(&other).unwrap();
    let other_acceptance = reopened
        .accept(other.intent_key.as_deref().unwrap(), binding(&other))
        .unwrap();
    let total_bytes = evidence_bytes + other_acceptance.payload.len();
    let unresolved = reopened
        .interrupted_records_with_limits(2, total_bytes)
        .unwrap();
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].request.instance_id, other.instance_id);
}

#[tokio::test]
async fn observed_settlement_checks_mixed_evidence_after_reopen() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("metadata.sqlite");
    let storage = Arc::new(MetadataStore::open(&path).unwrap());
    let (intents, valid, acceptance, _, _) =
        observed_fixture(durable_intents(storage.clone())).await;
    let mut invalid = request();
    invalid.intent_key = Some("ffffffff-ffff-ffff-ffff-ffffffffffff".into());
    let invalid_key = invalid.intent_key.as_deref().unwrap();
    assert!(valid.intent_key.as_deref().unwrap() < invalid_key);
    intents.reserve(&invalid).unwrap();
    intents.accept(invalid_key, binding(&invalid)).unwrap();
    storage
        .transaction(|tx| -> Result<(), StorageError> {
            tx.execute(
                "UPDATE launch_intents SET settlement=?2 WHERE intent_key=?1",
                params![invalid_key, br#"{"version":1}"#.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    let saved_rows = |storage: &MetadataStore| {
        storage
            .read(|db| -> Result<_, StorageError> {
                let mut query = db.prepare(
                    "SELECT intent_key,payload,state,terminal_ack,settlement FROM launch_intents ORDER BY intent_key",
                )?;
                Ok(query
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Vec<u8>>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, bool>(3)?,
                            row.get::<_, Option<Vec<u8>>>(4)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap()
    };
    let original = saved_rows(&storage);
    drop((intents, acceptance, storage));
    for _ in 0..2 {
        let storage = Arc::new(MetadataStore::open(&path).unwrap());
        let reopened = durable_intents(storage.clone());
        assert!(matches!(
            reopened.interrupted_records(),
            Err(LaunchError::IntentUnavailable)
        ));
        assert!(matches!(
            reopened.snapshot(valid.intent_key.as_deref().unwrap()).unwrap(),
            Some(LaunchIntentStatus::Accepted { session }) if session.view_model.terminal
        ));
        assert!(matches!(
            reopened.snapshot(invalid_key),
            Err(LaunchError::IntentUnavailable)
        ));
        assert_eq!(saved_rows(&storage), original);
        let indexed: usize = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT count(*) FROM launch_intents INDEXED BY launch_intents_unresolved
                     WHERE state IN ('accepted','interrupted') AND terminal_ack=0",
                    [],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(indexed, 2);
    }
}

#[tokio::test]
async fn observed_settlement_is_immutable_and_report_concordance_is_required() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let (intents, request, acceptance, session, report) =
        observed_fixture(durable_intents(storage.clone())).await;
    let key = request.intent_key.as_deref().unwrap();
    let bytes: Vec<u8> = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                [key],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    let observation = decode_settlement(&acceptance.record, &acceptance.payload, &bytes).unwrap();
    assert_eq!(acceptance.observe(&observation), Ok(true));
    let mut changed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    changed["observation"]["ended_at"] = "2026-01-01T00:00:00.000Z".into();
    let changed: SettlementRecord = serde_json::from_value(changed).unwrap();
    assert_eq!(
        acceptance.observe(&changed.observation),
        Err(ObservationError::Conflict)
    );
    storage
        .transaction(|tx| -> Result<(), StorageError> {
            tx.execute_batch("DROP TRIGGER refuse_report")?;
            Ok(())
        })
        .unwrap();
    let reports = intents.reports.as_ref().unwrap();
    for field in ["version", "launched", "ended", "exit", "boot", "outcome"] {
        let mut contradictory = report.clone();
        match field {
            "version" => {
                contradictory.version_id = "1.20.1".into();
                contradictory.scenario.version_id = Some("1.20.1".into());
            }
            "launched" => contradictory.launched_at = "2026-01-01T00:00:00.000Z".into(),
            "ended" => contradictory.recorded_at = "2026-01-01T00:00:01.000Z".into(),
            "exit" => contradictory.exit_code = Some(7),
            "boot" => contradictory.boot_duration_ms = Some(1),
            "outcome" => {
                contradictory.session_outcome.reason =
                    super::super::outcome::SessionExitReason::StartupFailed;
                contradictory.session_outcome.summary =
                    contradictory.session_outcome.summary().into();
            }
            _ => unreachable!(),
        }
        assert!(
            reports
                .record(contradictory, &super::super::logs::Redactor::new(vec![]))
                .is_err(),
            "{field}"
        );
        assert!(reports.get(&session.session_id).unwrap().is_none());
        assert!(!terminal_ack(&storage, key));
    }
    reports
        .record(report, &super::super::logs::Redactor::new(vec![]))
        .unwrap();
    assert!(terminal_ack(&storage, key));
    let Some(LaunchIntentStatus::Accepted { session }) = intents.snapshot(key).unwrap() else {
        panic!()
    };
    assert_ne!(session.notice.unwrap().tone, crate::public::Tone::Warn);
}

#[tokio::test]
async fn observed_settlement_rejects_unsupported_and_noncanonical_evidence() {
    for change in [
        "unsupported",
        "boolean",
        "malformed",
        "malformed_v1",
        "binding",
        "observation",
        "noncanonical",
    ] {
        let (_root, directories, storage, _) = recovery_fixture().await;
        let (intents, request, acceptance, _, _) =
            observed_fixture(durable_intents(storage.clone())).await;
        let key = request.intent_key.as_deref().unwrap();
        let original: Vec<u8> = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                    [key],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        let observation =
            decode_settlement(&acceptance.record, &acceptance.payload, &original).unwrap();
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                let bytes: Vec<u8> = tx.query_row(
                    "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                    [key],
                    |row| row.get(0),
                )?;
                let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                let altered = match change {
                    "unsupported" => {
                        value["version"] = 2.into();
                        serde_json::to_vec(&value).unwrap()
                    }
                    "boolean" => {
                        value["version"] = true.into();
                        serde_json::to_vec(&value).unwrap()
                    }
                    "malformed" => b"{".to_vec(),
                    "malformed_v1" => br#"{"version":1}"#.to_vec(),
                    "binding" => {
                        let mut settlement: SettlementRecord =
                            serde_json::from_slice(&bytes).unwrap();
                        settlement.accepted_payload[0] ^= 1;
                        serde_json::to_vec(&settlement).unwrap()
                    }
                    "observation" => {
                        value["observation"]["boot_observed"] = true.into();
                        let settlement: SettlementRecord = serde_json::from_value(value).unwrap();
                        serde_json::to_vec(&settlement).unwrap()
                    }
                    "noncanonical" => {
                        let mut bytes = bytes;
                        bytes.push(b' ');
                        bytes
                    }
                    _ => unreachable!(),
                };
                tx.execute(
                    "UPDATE launch_intents SET settlement=?2 WHERE intent_key=?1",
                    params![key, altered],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(intents.snapshot(key), Err(LaunchError::IntentUnavailable)),
            "{change}"
        );
        let restored = LaunchIntents::restore(
            storage.clone(),
            intents.reports.clone().unwrap(),
            &directories,
        );
        directories.library().try_preserve().unwrap();
        assert!(
            matches!(restored, Err(LaunchError::IntentUnavailable)),
            "{change}"
        );
        assert!(
            directories
                .library()
                .ensure_no_interrupted_launch()
                .is_err()
        );
        assert!(
            matches!(
                intents.interrupted_records(),
                Err(LaunchError::IntentUnavailable)
            ),
            "{change}"
        );
        assert!(!terminal_ack(&storage, key));
        assert_eq!(
            acceptance.observe(&observation),
            Err(ObservationError::Conflict)
        );
    }
}

#[tokio::test]
async fn observed_settlement_write_faults_retain_owner_until_verified_retry() {
    for trigger in [
        "CREATE TRIGGER refuse_settlement BEFORE UPDATE OF settlement ON launch_intents BEGIN SELECT RAISE(ABORT,'unavailable'); END;",
        "CREATE TRIGGER refuse_settlement BEFORE UPDATE OF settlement ON launch_intents BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER refuse_settlement AFTER UPDATE OF settlement ON launch_intents BEGIN UPDATE launch_intents SET settlement=NULL WHERE intent_key=NEW.intent_key; END;",
    ] {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        let intents = durable_intents(storage.clone());
        let request = request();
        let ReservedIntent::New {
            key, session_id, ..
        } = intents.reserve(&request).unwrap()
        else {
            panic!()
        };
        let acceptance = intents.accept(&key, binding(&request)).unwrap();
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                tx.execute_batch(trigger)?;
                Ok(())
            })
            .unwrap();
        let mut finish = Box::pin(super::super::session::finish_unstarted_for_test(
            acceptance,
            session_id.clone(),
            request.instance_id,
            "1.21.1".into(),
            intents.reports.clone().unwrap(),
            true,
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(200), &mut finish)
                .await
                .is_err()
        );
        assert!(
            intents
                .reports
                .as_ref()
                .unwrap()
                .get(&session_id)
                .unwrap()
                .is_none()
        );
        assert!(!terminal_ack(&storage, &key));
        assert_eq!(intents.interrupted_records().unwrap().len(), 1);
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                let settlement: Option<Vec<u8>> = tx.query_row(
                    "SELECT settlement FROM launch_intents WHERE intent_key=?1",
                    [&key],
                    |row| row.get(0),
                )?;
                assert!(settlement.is_none(), "failed publication must roll back");
                tx.execute_batch("DROP TRIGGER refuse_settlement")?;
                Ok(())
            })
            .unwrap();
        let (session, _) = tokio::time::timeout(std::time::Duration::from_secs(2), finish)
            .await
            .unwrap();
        assert_eq!(session.phase, super::super::session::SessionPhase::Exited);
        assert!(terminal_ack(&storage, &key));
        assert!(intents.interrupted_records().unwrap().is_empty());
    }
}

#[tokio::test]
async fn observed_settlement_without_durable_owner_does_not_release_failed_report() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    let intents = LaunchIntents::new(8);
    let request = request();
    let ReservedIntent::New {
        key, session_id, ..
    } = intents.reserve(&request).unwrap()
    else {
        panic!()
    };
    let acceptance = intents.accept(&key, binding(&request)).unwrap();
    refuse_reports(&storage);
    let mut finish = Box::pin(super::super::session::finish_unstarted_for_test(
        acceptance,
        session_id.clone(),
        request.instance_id,
        "1.21.1".into(),
        reports.clone(),
        true,
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut finish)
            .await
            .is_err()
    );
    assert!(reports.get(&session_id).unwrap().is_none());
    storage
        .transaction(|tx| -> Result<(), StorageError> {
            tx.execute_batch("DROP TRIGGER refuse_report")?;
            Ok(())
        })
        .unwrap();
    let (session, _) = tokio::time::timeout(std::time::Duration::from_secs(2), finish)
        .await
        .unwrap();
    assert_eq!(session.phase, super::super::session::SessionPhase::Exited);
    assert!(reports.get(&session_id).unwrap().is_some());
}

fn terminal_report(
    request: &LaunchRequest,
    session_id: String,
) -> super::super::reports::LaunchProofRecord {
    use crate::launch::{
        outcome::SessionOutcome,
        reports::{LaunchProofRecord, SessionReportInput},
    };
    let mut report = LaunchProofRecord::from_session(SessionReportInput {
        session_id,
        instance_id: request.instance_id.to_string(),
        version_id: "fixture".into(),
        launched_at: "2026-09-27T10:00:00.000Z".into(),
        ended_at: "2026-09-27T10:00:01.000Z".into(),
        outcome: SessionOutcome::spawn_failed(),
        entries: vec![],
        exit_code: None,
        boot_duration_ms: None,
        logs_dropped: 0,
    });
    report.scenario.version_id = Some("fixture".into());
    report
}

#[test]
fn shortcuts_require_acknowledged_direct_world_entry_and_the_original_directory() {
    use crate::launch::{
        QuickPlay,
        logs::Redactor,
        outcome::{SessionExitReason, SessionOutcomeKind},
    };
    let db = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(db.clone());
    let mut launch = request();
    launch.version_id = Some("fixture".into());
    let binding = binding(&launch);
    let world = QuickPlay::World {
        name: "Valley".into(),
    };
    let server = QuickPlay::Server {
        address: "example.org".into(),
    };
    for (n, target) in [
        world.clone(),
        server.clone(),
        QuickPlay::World {
            name: "Not loaded".into(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        launch.quick_play = Some(target);
        launch.intent_key = Some(uuid::Uuid::new_v4().to_string());
        let ReservedIntent::New {
            key, session_id, ..
        } = intents.reserve(&launch).unwrap()
        else {
            panic!()
        };
        intents.accept(&key, binding.clone()).unwrap();
        let mut report = terminal_report(&launch, session_id);
        report.recorded_at = format!("2026-09-27T10:00:0{}.000Z", n + 1);
        report.outcome = "exited".into();
        report.session_outcome.kind = SessionOutcomeKind::Clean;
        report.session_outcome.reason = SessionExitReason::CleanExit;
        report.session_outcome.summary = "Game closed".into();
        report.exit_code = Some(0);
        let stage = if n == 2 { "first_title" } else { "first_world" };
        report.stages.push(crate::launch::reports::observed(
            stage,
            "Minecraft",
            200,
            150,
        ));
        intents
            .reports
            .as_ref()
            .unwrap()
            .record(report, &Redactor::new(vec![]))
            .unwrap();
    }
    drop(intents);
    let reopened = durable_intents(db);
    let recent = |version, directory| {
        reopened
            .recent_targets(&launch.instance_id, version, &binding.library_id, directory)
            .unwrap()
    };
    assert_eq!(
        recent("fixture", &binding.directory_receipt),
        vec![world, server]
    );
    assert!(recent("other", &binding.directory_receipt).is_empty());
    assert!(recent("fixture", "replaced").is_empty());
}

fn insert_unacknowledged_report(
    storage: &MetadataStore,
    report: &super::super::reports::LaunchProofRecord,
) {
    let bytes = super::super::reports::encode_report(report).unwrap();
    storage.transaction(|tx| -> Result<(), StorageError> {
        tx.execute("INSERT INTO launch_reports(session_id,instance_id,recorded_at,payload) VALUES(?1,?2,?3,?4)",
            params![report.session_id, report.instance_id, report.recorded_at, bytes])?;
        Ok(())
    }).unwrap();
}

fn terminal_ack(storage: &MetadataStore, key: &str) -> bool {
    storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT terminal_ack FROM launch_intents WHERE intent_key=?1",
                [key],
                |row| row.get(0),
            )?)
        })
        .unwrap()
}

#[test]
fn version_reports_preserve_exact_terminal_acknowledgement() {
    use crate::launch::logs::Redactor;
    use axial_minecraft::loaders::{LoaderComponentId, installed_version_id_for};
    let loader = installed_version_id_for(LoaderComponentId::Fabric, "1.20.1", "0.19.5").unwrap();
    for (case, version) in [
        ("exact", "1.14.2 Pre-Release 4"),
        ("exact", "3D Shareware v1.34"),
        ("exact", loader.as_str()),
        ("raw_secret", &loader),
        ("coordinate_secret", &loader),
        ("different_loader", &loader),
        ("missing_version_proof", &loader),
    ] {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        let intents = durable_intents(storage.clone());
        let mut request = request();
        request.version_id = Some(version.to_owned());
        let key = request.intent_key.as_deref().unwrap();
        let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
            panic!()
        };
        intents.accept(key, binding(&request)).unwrap();
        let mut report = terminal_report(&request, session_id.clone());
        report.version_id = version.to_owned();
        report.scenario.version_id = Some(version.to_owned());
        let secrets = match case {
            "raw_secret" => vec![version[10..25].to_owned()],
            "coordinate_secret" => vec!["0.19.5".to_owned()],
            "different_loader" => {
                report.version_id =
                    installed_version_id_for(LoaderComponentId::Fabric, "1.20.1", "0.19.4")
                        .unwrap();
                report.scenario.version_id = Some(report.version_id.clone());
                vec![]
            }
            "missing_version_proof" => {
                report.version_id = "unknown".into();
                report.scenario.version_id = None;
                vec![]
            }
            _ => vec![],
        };
        let reports = intents.reports.as_ref().unwrap().clone();
        let result = reports.record(report.clone(), &Redactor::new(secrets));
        if case != "exact" {
            assert!(result.is_err(), "{case}");
            assert!(!terminal_ack(&storage, key));
            assert!(reports.get(&session_id).unwrap().is_none());
            continue;
        }
        result.unwrap();
        let saved = reports.get(&session_id).unwrap().unwrap();
        assert_eq!(saved.version_id, version);
        assert_eq!(saved.scenario.version_id.as_deref(), Some(version));
        assert!(terminal_ack(&storage, key));
        reports.record(report, &Redactor::new(vec![])).unwrap();
        drop(intents);
        let reopened = durable_intents(storage);
        assert!(
            reopened
                .interrupted_records_with_limits(0, 0)
                .unwrap()
                .is_empty()
        );
        assert!(
            matches!(reopened.snapshot(key).unwrap(), Some(LaunchIntentStatus::Accepted { session }) if session.session_id == session_id && session.view_model.terminal)
        );
        assert!(matches!(
            reopened.reserve(&request).unwrap(),
            ReservedIntent::Existing(_)
        ));
    }
}

#[test]
fn terminal_report_and_acknowledgement_commit_or_fail_together() {
    use crate::launch::logs::Redactor;
    for table in ["launch_reports", "launch_intents"] {
        for failure in ["IGNORE", "ABORT,'unavailable'"] {
            let storage = Arc::new(MetadataStore::in_memory().unwrap());
            let intents = durable_intents(storage.clone());
            let request = request();
            let key = request.intent_key.as_deref().unwrap();
            let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
                panic!()
            };
            intents.accept(key, binding(&request)).unwrap();
            let action = if table == "launch_reports" {
                "INSERT"
            } else {
                "UPDATE"
            };
            storage.transaction(|tx| -> Result<(), StorageError> {
                tx.execute_batch(&format!("CREATE TRIGGER refuse_terminal BEFORE {action} ON {table} BEGIN SELECT RAISE({failure}); END;"))?;
                Ok(())
            }).unwrap();
            let reports = intents.reports.as_ref().unwrap();
            let report = terminal_report(&request, session_id.clone());
            assert!(
                reports
                    .record(report.clone(), &Redactor::new(vec![]))
                    .is_err()
            );
            assert!(reports.get(&session_id).unwrap().is_none());
            assert!(!terminal_ack(&storage, key));
            storage
                .transaction(|tx| -> Result<(), StorageError> {
                    tx.execute_batch("DROP TRIGGER refuse_terminal")?;
                    Ok(())
                })
                .unwrap();
            reports
                .record(report.clone(), &Redactor::new(vec![]))
                .unwrap();
            assert!(terminal_ack(&storage, key));
            reports.record(report, &Redactor::new(vec![])).unwrap();
            assert!(
                intents
                    .interrupted_records_with_limits(0, 0)
                    .unwrap()
                    .is_empty()
            );
            let reopened = durable_intents(storage);
            assert!(matches!(
                reopened.reserve(&request).unwrap(),
                ReservedIntent::Existing(_)
            ));
        }
    }
}

#[test]
fn unacknowledged_terminal_reports_make_bounded_durable_progress() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    let mut saved = Vec::new();
    for _ in 0..5 {
        let request = request();
        let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
            panic!()
        };
        intents
            .accept(request.intent_key.as_deref().unwrap(), binding(&request))
            .unwrap();
        insert_unacknowledged_report(&storage, &terminal_report(&request, session_id));
        saved.push(request);
    }
    assert!(matches!(
        intents.interrupted_records_with_limits(2, MAX_RECOVERY_BYTES),
        Err(LaunchError::RecoveryIncomplete)
    ));
    assert_eq!(
        saved
            .iter()
            .filter(|request| terminal_ack(&storage, request.intent_key.as_deref().unwrap()))
            .count(),
        2
    );
    let reopened = durable_intents(storage.clone());
    assert!(matches!(
        reopened.interrupted_records_with_limits(2, MAX_RECOVERY_BYTES),
        Err(LaunchError::RecoveryIncomplete)
    ));
    assert!(
        reopened
            .interrupted_records_with_limits(2, MAX_RECOVERY_BYTES)
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened
            .interrupted_records_with_limits(0, 0)
            .unwrap()
            .is_empty()
    );
    for request in saved {
        assert!(matches!(
            reopened.reserve(&request).unwrap(),
            ReservedIntent::Existing(_)
        ));
    }
}

#[test]
fn noncanonical_or_misindexed_terminal_proof_never_acknowledges() {
    for corruption in ["instance", "recorded_at", "payload", "pending"] {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        let intents = durable_intents(storage.clone());
        let request = request();
        let key = request.intent_key.as_deref().unwrap();
        let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
            panic!()
        };
        if corruption != "pending" {
            intents.accept(key, binding(&request)).unwrap();
        }
        let report = terminal_report(&request, session_id.clone());
        insert_unacknowledged_report(&storage, &report);
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                match corruption {
                    "instance" => {
                        tx.execute("UPDATE launch_reports SET instance_id='different'", [])?;
                    }
                    "recorded_at" => {
                        tx.execute(
                            "UPDATE launch_reports SET recorded_at='2026-09-28T10:00:01.000Z'",
                            [],
                        )?;
                    }
                    "payload" => {
                        let mut changed = report.clone();
                        changed.outcome = "not-the-recorded-outcome".into();
                        tx.execute(
                            "UPDATE launch_reports SET payload=?1",
                            [serde_json::to_vec(&changed).unwrap()],
                        )?;
                    }
                    _ => {}
                }
                Ok(())
            })
            .unwrap();
        let result = intents
            .reports
            .as_ref()
            .unwrap()
            .acknowledge_intent(&session_id);
        if corruption != "pending" {
            assert!(result.is_err(), "{corruption}");
        }
        assert!(!terminal_ack(&storage, key));
    }
}

async fn recovery_fixture() -> (
    tempfile::TempDir,
    InstanceDirectories,
    Arc<MetadataStore>,
    LaunchRequest,
) {
    use crate::instances::create::{CreateInstanceRequest, CreateTarget};
    let fixture = crate::testing::Fixture::new();
    let instances = fixture.instances();
    let instance = instances
        .create(
            CreateInstanceRequest {
                name: "Restart binding".into(),
                selection_id: "1.20.1".into(),
                ..Default::default()
            },
            CreateTarget {
                selection_id: "1.20.1".into(),
                version_id: "1.20.1".into(),
                minecraft_version: "1.20.1".into(),
                loader_key: "vanilla".into(),
            },
            instances.creation_admission_for_tests().await.unwrap(),
        )
        .unwrap()
        .join()
        .await
        .unwrap()
        .unwrap();
    let mut request = request();
    request.instance_id = instance.id;
    (fixture.root, fixture.directories, fixture.storage, request)
}

fn accept_admitted(
    intents: &LaunchIntents,
    directories: &InstanceDirectories,
    request: &LaunchRequest,
) -> IntentBinding {
    let instance = directories.admit(&request.instance_id).unwrap();
    let application = directories.library().admit_application_root().unwrap();
    let binding = IntentBinding::capture(&instance, &application).unwrap();
    intents.reserve(request).unwrap();
    intents
        .accept(request.intent_key.as_deref().unwrap(), binding.clone())
        .unwrap();
    binding
}

#[tokio::test]
async fn accepted_binding_restores_target_artifact_and_root_admission() {
    let (_root, directories, storage, request) = recovery_fixture().await;
    let intents = durable_intents(storage.clone());
    let binding = accept_admitted(&intents, &directories, &request);
    let key = request.intent_key.as_deref().unwrap();
    let (payload, state): (Vec<u8>, String) = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT payload,state FROM launch_intents WHERE intent_key=?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(state, "accepted");
    assert_eq!(
        decode_intent(key, &payload).unwrap().binding,
        Some(binding.clone())
    );
    drop(intents);
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    assert!(LaunchIntents::needs_recovery(storage.clone(), reports.clone()).unwrap());
    let restored = LaunchIntents::restore(storage, reports, &directories).unwrap();
    assert!(restored.has_interrupted_launches());
    assert!(matches!(
        restored.snapshot(key).unwrap(),
        Some(LaunchIntentStatus::Interrupted { .. })
    ));
    assert!(directories.admit(&request.instance_id).is_err());
    assert!(
        directories
            .exclusions()
            .try_acquire(
                std::iter::empty::<String>(),
                [crate::install::queue::library_artifact(&binding.library_id)]
            )
            .is_err()
    );
    assert!(
        directories
            .exclusions()
            .try_acquire_read_artifacts(
                ["unrelated"],
                [crate::install::queue::library_artifact(&binding.library_id)]
            )
            .is_ok()
    );
    assert!(directories.library().begin_switch().is_err());
    let retained = restored.clone();
    drop(restored);
    assert!(directories.admit(&request.instance_id).is_err());
    drop(retained);
    // Lifecycle protection is sticky, not the lifetime of this status owner.
    assert!(directories.library().begin_switch().is_err());
    directories.library().close_admission();
    assert!(directories.library().take_reset_session().is_err());
}

#[tokio::test]
async fn missing_or_changed_binding_refuses_startup_and_leaves_lifecycle_fenced() {
    for change in [
        "missing",
        "version",
        "library",
        "application",
        "directory",
        "invalid",
    ] {
        let (_root, directories, storage, request) = recovery_fixture().await;
        let intents = durable_intents(storage.clone());
        accept_admitted(&intents, &directories, &request);
        let key = request.intent_key.as_deref().unwrap();
        let mut record = intents.record(key).unwrap().unwrap();
        match change {
            "missing" => record.binding = None,
            "version" => record.binding.as_mut().unwrap().version = 2,
            "library" => record.binding.as_mut().unwrap().library_root[0] ^= 1,
            "application" => record.binding.as_mut().unwrap().application_root[0] ^= 1,
            "directory" => record.binding.as_mut().unwrap().directory_receipt.push('0'),
            _ => {}
        }
        let payload = if change == "invalid" {
            b"invalid json".to_vec()
        } else {
            serde_json::to_vec(&record).unwrap()
        };
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                tx.execute(
                    "UPDATE launch_intents SET payload=?2 WHERE intent_key=?1",
                    params![key, payload],
                )?;
                Ok(())
            })
            .unwrap();
        drop(intents);
        let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
        assert!(
            LaunchIntents::restore(storage, reports, &directories).is_err(),
            "{change}"
        );
        assert!(directories.library().begin_switch().is_err(), "{change}");
    }
}

#[tokio::test]
async fn replaced_directory_is_not_rebound_from_matching_registry_metadata() {
    let (root, directories, storage, request) = recovery_fixture().await;
    let intents = durable_intents(storage.clone());
    let binding = accept_admitted(&intents, &directories, &request);
    drop(intents);
    let original = root.path().join("instances").join(&binding.directory_name);
    let displaced = root.path().join("displaced-instance");
    std::fs::rename(&original, &displaced).unwrap();
    std::fs::create_dir(&original).unwrap();
    std::fs::write(original.join("canary"), b"unrelated replacement").unwrap();
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    assert!(LaunchIntents::restore(storage, reports, &directories).is_err());
    assert_eq!(
        std::fs::read(original.join("canary")).unwrap(),
        b"unrelated replacement"
    );
    assert!(displaced.join("mods").is_dir());
    assert!(directories.library().begin_switch().is_err());
}

#[tokio::test]
async fn ignored_or_failed_acceptance_does_not_persist_a_binding() {
    for failure in ["IGNORE", "ABORT,'unavailable'"] {
        let (_root, directories, storage, request) = recovery_fixture().await;
        let intents = durable_intents(storage.clone());
        let instance = directories.admit(&request.instance_id).unwrap();
        let application = directories.library().admit_application_root().unwrap();
        let binding = IntentBinding::capture(&instance, &application).unwrap();
        intents.reserve(&request).unwrap();
        storage.transaction(|tx| -> Result<(), StorageError> {
            tx.execute_batch(&format!("CREATE TRIGGER refuse_accept BEFORE UPDATE ON launch_intents WHEN NEW.state='accepted' BEGIN SELECT RAISE({failure}); END;"))?;
            Ok(())
        }).unwrap();
        let key = request.intent_key.as_deref().unwrap();
        assert!(intents.accept(key, binding).is_err());
        let (payload, state): (Vec<u8>, String) = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT payload,state FROM launch_intents WHERE intent_key=?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(state, "pending");
        assert!(decode_intent(key, &payload).unwrap().binding.is_none());
        assert!(intents.record(key).unwrap().unwrap().binding.is_none());
    }
}

#[test]
fn recovery_refuses_missing_metadata_and_excessive_total_work() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    assert!(LaunchIntents::needs_recovery(storage.clone(), reports.clone()).is_err());
    storage.migrate(&[INTENT_MIGRATION]).unwrap();
    storage
        .transaction(|tx| -> Result<(), StorageError> {
            for _ in 0..=MAX_RECOVERY_INTENTS {
                let request = request();
                let record = IntentRecord {
                    request,
                    context: None,
                    session_id: uuid::Uuid::new_v4().to_string(),
                    binding: None,
                };
                tx.execute(
                    "INSERT INTO launch_intents(intent_key,payload,state) VALUES(?1,?2,'accepted')",
                    params![
                        record.request.intent_key,
                        serde_json::to_vec(&record).unwrap()
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        LaunchIntents::needs_recovery(storage, reports),
        Err(LaunchError::AtCapacity)
    );
}

#[test]
fn recovery_bounds_aggregate_payload_bytes() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    storage
        .transaction(|tx| -> Result<(), StorageError> {
            for _ in 0..2 {
                let record = IntentRecord {
                    request: request(),
                    context: None,
                    session_id: uuid::Uuid::new_v4().to_string(),
                    binding: None,
                };
                tx.execute(
                    "INSERT INTO launch_intents(intent_key,payload,state) VALUES(?1,?2,'accepted')",
                    params![
                        record.request.intent_key,
                        serde_json::to_vec(&record).unwrap()
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let single_payload_bytes = storage
        .read(|db| -> Result<usize, StorageError> {
            Ok(db.query_row(
                "SELECT length(payload) FROM launch_intents LIMIT 1",
                [],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert!(matches!(
        intents.interrupted_records_with_limits(4096, single_payload_bytes),
        Err(LaunchError::AtCapacity)
    ));
}

#[tokio::test]
async fn physical_binding_restores_in_a_fresh_process() {
    let (root, directories, storage, request) = recovery_fixture().await;
    let intents = durable_intents(storage.clone());
    let binding = accept_admitted(&intents, &directories, &request);
    drop(intents);
    directories.library().try_preserve().unwrap();
    drop(directories);
    drop(storage);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "launch::coordinator::tests::physical_binding_restart_helper",
            "--ignored",
        ])
        .env("AXIAL_LAUNCH_BINDING_TEST_ROOT", root.path())
        .env("AXIAL_LAUNCH_BINDING_TEST_LIBRARY", binding.library_id)
        .env(
            "AXIAL_LAUNCH_BINDING_TEST_INSTANCE",
            request.instance_id.to_string(),
        )
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "fresh-process binding fixture invoked by physical_binding_restores_in_a_fresh_process"]
fn physical_binding_restart_helper() {
    use crate::{
        instances::directory::Registry,
        library::{LibraryId, LibraryLifecycle, LibraryOpenOutcome},
        tasks::Exclusions,
    };
    let root =
        std::path::PathBuf::from(std::env::var_os("AXIAL_LAUNCH_BINDING_TEST_ROOT").unwrap());
    let id =
        LibraryId::parse(&std::env::var("AXIAL_LAUNCH_BINDING_TEST_LIBRARY").unwrap()).unwrap();
    let instance: InstanceId = std::env::var("AXIAL_LAUNCH_BINDING_TEST_INSTANCE")
        .unwrap()
        .parse()
        .unwrap();
    let library = match LibraryLifecycle::open_with_id(&root, id) {
        LibraryOpenOutcome::Ready(library) => library,
        other => panic!("reopen fixture: {other:?}"),
    };
    let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
    let directories =
        InstanceDirectories::new(Registry::new(storage.clone()), library, Exclusions::new());
    let restored = LaunchIntents::restore(storage, reports, &directories).unwrap();
    assert!(restored.has_interrupted_launches());
    assert!(directories.admit(&instance).is_err());
}

#[test]
fn restart_before_acceptance_reuses_the_reserved_session_and_captured_request() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let path = root.path().join("metadata.sqlite");
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    let context = Some("benchmark scenario".to_owned());
    let session_id = {
        let intents = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
        let reserved = intents.reserve_identity(&request, context.clone()).unwrap();
        let ReservedIntent::New { session_id, .. } =
            intents.reserve_context(&request, context.clone()).unwrap()
        else {
            panic!()
        };
        assert_eq!(reserved, session_id);
        assert!(matches!(
            intents.reserve_context(&request, context.clone()).unwrap(),
            ReservedIntent::Existing(_)
        ));
        session_id
    };
    let recovered = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
    assert_eq!(recovered.record(key).unwrap().unwrap().request, request);
    let ReservedIntent::New {
        session_id: retry_id,
        ..
    } = recovered.reserve_context(&request, context).unwrap()
    else {
        panic!()
    };
    assert_eq!(retry_id, session_id);
}

#[test]
fn restart_after_acceptance_retains_interruption_without_authorizing_a_spawn() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let path = root.path().join("metadata.sqlite");
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    let session_id = {
        let intents = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
        let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
            panic!()
        };
        intents.accept(key, binding(&request)).unwrap();
        session_id
    };
    let recovered = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
    let ReservedIntent::Existing(receiver) = recovered.reserve(&request).unwrap() else {
        panic!("accepted intent was retried")
    };
    assert!(
        matches!(&*receiver.borrow(), LaunchIntentStatus::Interrupted { session_id: saved } if saved == &session_id)
    );
    assert_eq!(
        recovered.accept(key, binding(&request)).map(|_| ()),
        Err(LaunchError::IntentConflict)
    );
    let mut different = request.clone();
    different.instance_id = InstanceId::new();
    assert!(matches!(
        recovered.reserve(&different),
        Err(LaunchError::IntentConflict)
    ));
}

#[test]
fn ordinary_preparation_without_acceptance_is_rejected_after_disk_reopen() {
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let path = root.path().join("metadata.sqlite");
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    {
        let intents = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
        assert!(matches!(
            intents.reserve(&request).unwrap(),
            ReservedIntent::New { .. }
        ));
    }
    for _ in 0..2 {
        let recovered = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
        assert!(
            matches!(recovered.snapshot(key).unwrap(), Some(LaunchIntentStatus::Rejected { error }) if error.code == LaunchError::PreparationFailed)
        );
        assert!(matches!(
            recovered.reserve(&request).unwrap(),
            ReservedIntent::Existing(_)
        ));
    }
}

#[test]
fn accepted_terminal_proof_survives_disk_reopen() {
    use crate::launch::{logs::Redactor, outcome::SessionOutcome, session::SessionPhase};
    for mismatch in [None, Some("instance"), Some("scenario")] {
        let root =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let path = root.path().join("metadata.sqlite");
        let request = request();
        let key = request.intent_key.as_deref().unwrap();
        let launched_at = "2026-09-27T10:00:00.000Z";
        let session_id = {
            let intents = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
            let ReservedIntent::New { session_id, .. } = intents.reserve(&request).unwrap() else {
                panic!()
            };
            intents.accept(key, binding(&request)).unwrap();
            let mut report = terminal_report(&request, session_id.clone());
            if mismatch == Some("instance") {
                report.instance_id = InstanceId::new().to_string();
            }
            if mismatch == Some("scenario") {
                report.scenario.benchmark_id = Some("unrelated".into());
            }
            if mismatch.is_some() {
                assert!(
                    intents
                        .reports
                        .as_ref()
                        .unwrap()
                        .record(report.clone(), &Redactor::new(vec![]))
                        .is_err()
                );
            }
            // Exercise retained proof validation independently of write admission.
            insert_unacknowledged_report(intents.storage.as_ref().unwrap(), &report);
            session_id
        };
        let recovered = durable_intents(Arc::new(MetadataStore::open(&path).unwrap()));
        if mismatch.is_some() {
            assert!(recovered.interrupted_records().is_err());
            assert!(matches!(
                recovered.snapshot(key),
                Err(LaunchError::IntentUnavailable)
            ));
            assert!(matches!(
                recovered.reserve(&request),
                Err(LaunchError::IntentUnavailable)
            ));
            continue;
        }
        assert!(recovered.interrupted_records().unwrap().is_empty());
        let Some(LaunchIntentStatus::Accepted { session }) = recovered.snapshot(key).unwrap()
        else {
            panic!("terminal proof lost")
        };
        assert_eq!(session.session_id, session_id);
        assert_eq!(session.instance_id, request.instance_id);
        assert_eq!(session.launched_at, launched_at);
        assert_eq!(session.phase, SessionPhase::Exited);
        assert_eq!(session.outcome, Some(SessionOutcome::spawn_failed()));
        assert!(session.view_model.terminal && session.tree_settled && session.output_drained);
        assert!(!session.process_alive && !session.stop_allowed);
        assert_eq!(session.pid, None);
        assert_eq!(session.started_at_ms, None);
        assert!(matches!(
            recovered.reserve(&request).unwrap(),
            ReservedIntent::Existing(_)
        ));
    }
}

#[test]
fn acceptance_storage_failure_keeps_preparation_safely_retryable() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    let context = Some("benchmark scenario".to_owned());
    let ReservedIntent::New { session_id, .. } =
        intents.reserve_context(&request, context.clone()).unwrap()
    else {
        panic!()
    };
    storage.transaction(|tx| -> Result<(), StorageError> {
        tx.execute_batch("CREATE TRIGGER refuse_accept BEFORE UPDATE ON launch_intents WHEN NEW.state='accepted' BEGIN SELECT RAISE(ABORT,'unavailable'); END;")?;
        Ok(())
    }).unwrap();
    assert_eq!(
        intents.accept(key, binding(&request)).map(|_| ()),
        Err(LaunchError::IntentUnavailable)
    );
    let recovered = durable_intents(storage);
    let ReservedIntent::New {
        session_id: retry_id,
        ..
    } = recovered.reserve_context(&request, context).unwrap()
    else {
        panic!()
    };
    assert_eq!(retry_id, session_id);
}

#[test]
fn restart_retains_rejection_and_refuses_changed_benchmark_context() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    intents
        .reserve_context(&request, Some("baseline".into()))
        .unwrap();
    intents.settle(key, Err(LaunchError::AccountUnavailable));
    let recovered = durable_intents(storage);
    let ReservedIntent::Existing(receiver) = recovered
        .reserve_context(&request, Some("baseline".into()))
        .unwrap()
    else {
        panic!()
    };
    assert!(
        matches!(&*receiver.borrow(), LaunchIntentStatus::Rejected { error } if error.code == LaunchError::AccountUnavailable)
    );
    assert!(matches!(
        recovered.reserve_context(&request, Some("managed".into())),
        Err(LaunchError::IntentConflict)
    ));
}

#[test]
fn panic_after_acceptance_preserves_uncertain_process_ownership() {
    let storage = Arc::new(MetadataStore::in_memory().unwrap());
    let intents = durable_intents(storage.clone());
    let request = request();
    let key = request.intent_key.as_deref().unwrap();
    let session_id = intents.reserve_identity(&request, None).unwrap();
    assert_eq!(
        intents.accept(key, binding(&request)).map(|_| ()),
        Err(LaunchError::IntentConflict)
    );
    intents.reserve(&request).unwrap();
    intents.accept(key, binding(&request)).unwrap();
    intents.abandon(key);
    assert!(
        matches!(intents.snapshot(key).unwrap(), Some(LaunchIntentStatus::Interrupted { session_id: id }) if id == session_id)
    );
    let recovered = durable_intents(storage);
    assert!(
        matches!(recovered.snapshot(key).unwrap(), Some(LaunchIntentStatus::Interrupted { session_id: id }) if id == session_id)
    );
}

#[test]
fn capacity_refuses_new_work_without_discarding_old_intents() {
    let intents = LaunchIntents::new(1);
    let first = request();
    assert!(matches!(
        intents.reserve(&first),
        Ok(ReservedIntent::New { .. })
    ));
    assert!(matches!(
        intents.reserve(&request()),
        Err(LaunchError::AtCapacity)
    ));
    assert!(matches!(
        intents.reserve(&first),
        Ok(ReservedIntent::Existing(_))
    ));
}

#[test]
fn transport_cannot_supply_command_authority() {
    let id = InstanceId::new();
    let value =
        serde_json::json!({"instance_id": id, "program": "/bin/sh", "args": ["-c", "true"]});
    assert!(serde_json::from_value::<LaunchRequest>(value).is_err());
    let mut invalid = request();
    invalid.intent_key = Some("../intent".into());
    assert_eq!(invalid.validate(), Err(LaunchError::InvalidIntent));
    invalid.intent_key = None;
    invalid.max_memory_mb = Some(-1);
    assert_eq!(invalid.validate(), Err(LaunchError::InvalidMemory));
}

#[cfg(unix)]
#[tokio::test]
async fn play_admits_settled_managed_files_and_refuses_changed_ones_through_the_owner() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let admitted = coordinator.admit(&id).unwrap();
    crate::composition::duplicate::seed_managed(&admitted).await;
    let mods = admitted
        .game_directory()
        .read_projection()
        .unwrap()
        .join("mods");
    let prepare = |admitted: RegisteredInstance| {
        let coordinator = coordinator.clone();
        let id = id.clone();
        async move {
            let native_retention = Mutex::new(None);
            let libraries = Arc::new(super::super::libraries::Retention::new(
                admitted.game_directory().clone(),
            ));
            let mut request = request();
            request.instance_id = id;
            request.username = None;
            let prepared = coordinator
                .prepare(
                    admitted,
                    &request,
                    &CancellationToken::new(),
                    &native_retention,
                    libraries.clone(),
                    super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
                )
                .await;
            let composition = match &prepared {
                Ok(prepared) => Some(
                    axial_resource::process_physical_work()
                        .admit(prepared.validated_command().revalidation_request())
                        .await
                        .unwrap()
                        .run_inline(|workers| prepared.revalidate_composition(workers)),
                ),
                Err(_) => None,
            };
            if let Ok(prepared) = prepared.as_ref() {
                super::super::prepare::settle_natives(prepared.natives()).await;
            }
            super::super::libraries::settle(libraries).await;
            (prepared.map(drop), composition)
        }
    };
    let (settled, composition) = prepare(admitted).await;
    let original = std::fs::read(mods.join("current.jar")).unwrap();
    std::fs::write(mods.join("current.jar"), b"externally changed").unwrap();
    let (changed, _) = prepare(coordinator.admit(&id).unwrap()).await;
    std::fs::write(mods.join("current.jar"), original).unwrap();
    let retained = coordinator.compositions.has_unsettled_effects();
    let recovered = coordinator.compositions.recover_pending().await;
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(settled, Ok(()));
    assert!(matches!(composition, Some(Ok(()))));
    assert_eq!(changed, Err(LaunchError::PerformanceUnsettled));
    assert!(
        retained,
        "the changed composition stays owned until recovery settles it"
    );
    assert_eq!(recovered.unwrap(), 1);
}
