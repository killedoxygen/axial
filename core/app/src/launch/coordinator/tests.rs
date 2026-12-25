use super::{installation::adopt, *};

#[test]
fn managed_vanilla_uses_the_same_metadata_threshold_with_either_optimization_setting() {
    use crate::launch::{jvm, resources};
    use crate::settings::InstanceSettings;

    let host = resources::HostResources::sample(16384, 3800, None);
    for auto_optimize in [false, true] {
        let settings = InstanceSettings {
            auto_optimize,
            ..Default::default()
        }
        .effective(&Default::default())
        .unwrap();
        // The game refuses to start when it should begin with more than it may use.
        let small = launch_options(&settings, 256).unwrap();
        assert_eq!(
            (small.min_memory_mb, small.max_memory_mb),
            (Some(256), Some(256))
        );
        let mut options = launch_options(&settings, 4096).unwrap();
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

    let (root, directories, storage, request) = instance_fixture().await;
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
    let root_pin = directories.library().admit_application_root().unwrap();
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
    let coordinator = LaunchCoordinator::new(
        directories,
        accounts,
        settings,
        installs,
        RuntimeDiscovery::new(cache, tasks.clone())
            .with_probe_timeout_for_test(std::time::Duration::from_secs(60)),
        auth,
        skins,
        SessionManager::new(tasks.clone(), storage).unwrap(),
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
        .read(|db| -> crate::storage::StorageResult<_> {
            Ok(db.query_row(
                "SELECT (SELECT count(*) FROM content_batches) + (SELECT count(*) FROM running_games)",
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
        let settled = coordinator.intent(&key).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(settled).unwrap(),
            serde_json::json!({"state":"rejected", "error":expected, "code":"runtime_unavailable"})
        );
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
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_reserves_observed_damage_revalidation_before_publication() {
    let (root, coordinator, id) = preflight_fixture().await;
    std::fs::write(root.path().join("probe-release"), b"release").unwrap();
    let client = root.path().join("versions/1.20.1/1.20.1.jar");
    std::fs::remove_file(&client).unwrap();
    let mut ordinary = coordinator.preflight_projection(None, InventoryBudget::projection());
    ordinary.finalize_scan = true;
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
    limited.finalize_scan = true;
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
    let admitted = coordinator.instances.admit_to_play(&id).unwrap();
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
fn a_runtime_failure_keeps_the_public_code() {
    let cause = JavaDiscoveryError::IncompatibleVersion {
        required: 17,
        actual: 21,
    };
    let response = LaunchErrorResponse::from(LaunchError::RuntimeFailure(cause.clone()));
    assert_eq!(response.error, cause.to_string());
    assert_eq!(
        serde_json::to_value(response.code).unwrap(),
        serde_json::json!("runtime_unavailable")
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

    let (root, coordinator, _) = preflight_fixture().await;
    let storage = Arc::new(MetadataStore::open(root.path().join("metadata.sqlite")).unwrap());
    let reports = super::super::reports::LaunchReportStore::new(storage).unwrap();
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
        Some(LaunchIntentView::Rejected { code, .. }) if code == LaunchError::InstallUnavailable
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
        let foreground = busy
            .then(|| coordinator.instances.admit_to_play(&id))
            .transpose();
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
        let admitted = coordinator.instances.admit_to_play(&id).unwrap();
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
        let super::super::delivery::Execution { backend, args } =
            super::super::delivery::select(command.delivery.as_ref(), command.args());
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

        let admitted = coordinator.instances.admit_to_play(&id).unwrap();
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
        let admitted = coordinator.instances.admit_to_play(&id).unwrap();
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
    let foreground = coordinator.instances.admit_to_play(&id);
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
                    let admitted = coordinator
                        .instances
                        .admit_to_play(&id)
                        .map_err(instance_error)?;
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
                "foreground" => {
                    foreground = Some(
                        coordinator
                            .instances
                            .admit_to_play(&id)
                            .map_err(instance_error)?,
                    )
                }
                "capacity_foreground" => {
                    foreground = Some(
                        coordinator
                            .instances
                            .admit_to_play(&id)
                            .map_err(instance_error)?,
                    );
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
    let foreground_available = coordinator.instances.admit_to_play(&id).is_ok();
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

#[cfg(unix)]
#[tokio::test]
async fn pre_spawn_proof_waits_for_library_scratch_without_spawning() {
    use super::super::{
        libraries,
        prepare::tests::{attach_game_libraries, fixture},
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
    for release in [false, true] {
        let (root, mut prepared) = fixture().await;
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
        storage.migrate(crate::storage::SCHEMA).unwrap();
        // The command's library proof needs scratch that is held elsewhere.
        let available = work
            .snapshot(PhysicalWorkClass::Foreground)
            .available_scratch_bytes;
        let mut scratch = Some(work.try_reserve_scratch(available).unwrap());

        let tasks = TaskOwner::new(2).unwrap();
        let sessions = SessionManager::new(tasks.clone(), storage.clone()).unwrap();
        let session_id = sessions.start(prepared, None).await.unwrap().session_id;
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
        let left: i64 = storage
            .read(|db| -> crate::storage::StorageResult<_> {
                Ok(db.query_row("SELECT count(*) FROM running_games", [], |row| row.get(0))?)
            })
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
            session_shutdown.is_ok() && task_shutdown.is_ok(),
            left,
        ));
        fixtures.push(root.keep());
    }
    let settled = work.snapshot(PhysicalWorkClass::Foreground);
    eprintln!("pre-spawn diagnostic fixtures: {fixtures:?}");

    // Held scratch keeps the accepted session waiting with no process: Stop
    // settles it without a child, and releasing the scratch spawns the game,
    // whose owner then stops it and joins its tree and output.
    let (stopped, released) = (&outcomes[0], &outcomes[1]);
    assert!(stopped.1, "no process appears while proof scratch is held");
    assert_eq!(stopped.2, (SessionPhase::Starting, None));
    assert_eq!(stopped.4, Some((false, false, true, true)));
    assert_eq!((stopped.5, stopped.6), (true, 0));
    assert!(released.1, "no process appears while proof scratch is held");
    assert_eq!(released.2, (SessionPhase::Starting, None));
    assert_eq!(released.3, Some(true));
    assert_eq!(released.4, Some((true, false, true, true)));
    assert_eq!((released.5, released.6), (true, 0));
    assert_eq!(settled, idle);
    for fixture in fixtures {
        std::fs::remove_dir_all(fixture).unwrap();
    }
}

async fn instance_fixture() -> (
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
                name: "Fixture".into(),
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

#[test]
fn a_repeated_request_gets_the_one_answer_and_cannot_change_its_target() {
    let intents = LaunchIntents::default();
    let request = request();
    let (_, intent) = intents.reserve(&request).unwrap();
    let (status, second) = intents.reserve(&request).unwrap();
    assert!(second.is_none(), "one key starts one game");
    let mut other = request.clone();
    other.instance_id = InstanceId::new();
    assert!(matches!(
        intents.reserve(&other),
        Err(LaunchError::IntentConflict)
    ));
    // A preparation that panics answers nobody.
    drop(intent);
    assert!(matches!(
        &*status.borrow(),
        LaunchIntentView::Rejected { code, .. } if *code == LaunchError::PreparationFailed
    ));
}
