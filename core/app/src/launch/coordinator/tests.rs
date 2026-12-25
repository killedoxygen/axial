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
async fn launch_fixture() -> (tempfile::TempDir, LaunchCoordinator, InstanceId) {
    launch_fixture_with_credentials(Arc::new(
        crate::accounts::credential_store::CredentialStore::isolated_for_tests(),
    ))
    .await
}

#[cfg(unix)]
async fn launch_fixture_with_credentials(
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
                "performance_mode":"vanilla",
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
    let root_pin = directories.library().admit().unwrap();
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
async fn assert_runtime_failure_keeps_safe_cause(missing: bool) {
    let (root, coordinator, id) = launch_fixture().await;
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
    let refusal = coordinator.launch(request.clone()).await.unwrap_err();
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
    let wire = serde_json::to_value(LaunchErrorResponse::from(refusal)).unwrap();
    assert_eq!(wire["code"], "runtime_unavailable");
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
async fn missing_or_wrong_java_keeps_a_safe_cause() {
    for missing in [true, false] {
        assert_runtime_failure_keeps_safe_cause(missing).await;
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
    let (_root, coordinator, id) = launch_fixture().await;
    coordinator
        .settings
        .update(
            serde_json::from_value(serde_json::json!({
                "java_path_override": "",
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
async fn known_missing_ownership_refuses_the_launch_without_a_refresh() {
    use crate::accounts::{
        credential_store::CredentialStore, credentials::Credentials, microsoft::MinecraftProfile,
        model::MicrosoftIdentity, session::AuthError,
    };

    let credentials = Arc::new(CredentialStore::isolated_for_tests());
    let (_root, coordinator, _) = launch_fixture_with_credentials(credentials.clone()).await;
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
    let mut work = coordinator.tasks.subscribe();
    let prepared = coordinator.prepare_auth(capture.clone()).await;
    let implicit_refresh = work.has_changed().unwrap();
    work.borrow_and_update();
    let unchanged = coordinator.accounts.validate_capture(&capture).is_ok();
    let secure_after = credentials.status(&account_id).await.unwrap();
    assert_eq!(
        coordinator.auth.credentials(&capture).await.unwrap(),
        secrets
    );

    identity.owns_minecraft_java = true;
    coordinator
        .accounts
        .refresh_account_microsoft(&capture, identity)
        .unwrap();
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
    assert!(matches!(stale, Err(LaunchError::AccountChanged)));
    assert!(coordinator.sessions.snapshots().is_empty());
    assert!(coordinator.tasks.status().is_idle());
}

#[cfg(unix)]
#[tokio::test]
async fn a_prepared_launch_ignores_what_others_put_into_the_versions_folder() {
    use futures_util::FutureExt;
    use std::time::Duration;

    let (root, coordinator, id) = launch_fixture().await;
    let registry = coordinator.instances.registry();
    registry
        .update(
            &id,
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
        let foreign = root.path().join("versions/foreign");
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(foreign.join("foreign.json"), b"{not valid").unwrap();
        let checked = super::super::prepare::tests::validate_before_spawn(&prepared).await;
        drop(prepared);
        assert_eq!(checked, Ok(()));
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
        if let Err(panic) = journey {
            std::panic::resume_unwind(panic);
        }
    }));
    if let Err(panic) = verification {
        eprintln!(
            "Retained prepared launch fixture: {}",
            root.keep().display()
        );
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
        let (root, coordinator, id) = launch_fixture().await;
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

#[test]
fn a_launch_outlasts_a_new_skin_but_not_another_sign_in() {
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
    let launch = CapturedSelection::from_account(before.clone());
    launch.validate(&accounts).unwrap();
    accounts
        .create_offline_with_preconditions(
            "Elsewhere",
            crate::accounts::model::AccountPreconditions::default(),
        )
        .unwrap();
    assert!(launch.validate(&accounts).is_err());
    accounts.select(before.account_id()).unwrap();
    launch.validate(&accounts).unwrap();
    identity.login_id = uuid::Uuid::new_v4().to_string();
    identity.credential_revision = 2;
    accounts
        .commit_microsoft(accounts.selection_revision().unwrap(), identity)
        .unwrap();
    assert!(launch.validate(&accounts).is_err());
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
            instances.directories().library().admit().unwrap(),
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
