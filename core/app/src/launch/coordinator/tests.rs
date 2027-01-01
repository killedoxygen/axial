use super::{installation::adopt, *};
use crate::runtime::model::JavaRequirementRefusal;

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
        assert_eq!((small.min_memory_mb, small.max_memory_mb), (256, 256));
        let mut options = launch_options(&settings, 4096).unwrap();
        options.defer_metadata_gc = resources::has_startup_headroom(&host, 4096);
        for (major, size) in [(21, 64), (25, 128)] {
            options.launcher_args = jvm::automatic_args(major, resources::Room::Enough);
            let mut args = Vec::new();
            jvm::append_launcher_args(&mut args, &options);
            assert_eq!(args[0], format!("-XX:MetaspaceSize={size}M"));
        }
    }
}

#[cfg(unix)]
async fn launch_fixture() -> (tempfile::TempDir, LaunchCoordinator, InstanceId) {
    use crate::skins::ProfileMedia;
    use std::os::unix::fs::PermissionsExt;

    let (root, directories, storage, request) = instance_fixture().await;
    let tasks = TaskOwner::new(16);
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
    accounts.add_offline("Preflight").unwrap();
    let auth = Arc::new(AuthService::new(
        accounts.clone(),
        crate::accounts::sign_in::Seal::in_memory(),
        tasks.clone(),
    ));
    let root_pin = directories.library().admit().unwrap();
    let skins = ProfileMedia::new(
        storage.clone(),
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
        RuntimeDiscovery::new(cache, tasks.clone()),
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
    super::super::reports::LaunchReportStore::new(storage.clone()).unwrap();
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
    let key = request.intent_key.clone().unwrap();
    let refusal = coordinator.launch(request.clone()).await.unwrap_err();
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    assert!(coordinator.tasks.is_idle());
    assert!(coordinator.sessions.snapshots().is_empty());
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
                "SELECT (SELECT count(*) FROM content_batches) + (SELECT count(*) FROM running_games) + (SELECT count(*) FROM launch_reports)",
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

// No Java is installed. The early search must not install one, and the ordinary
// path refuses the launch.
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
    let native_retention = Mutex::new(None);
    let admitted = coordinator.instances.admit_to_play(&id).unwrap();
    let result = coordinator
        .prepare(
            admitted,
            &request,
            &cancellation,
            &native_retention,
            super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
            None,
        )
        .await;
    assert!(matches!(
        result,
        Err(LaunchError::RuntimeFailure(JavaDiscoveryError::Probe(
            JavaProbeError::Cancelled
        )))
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
    let cause = JavaDiscoveryError::from(JavaRequirementRefusal::IncompatibleVersion {
        required: 17,
        actual: 21,
    });
    let response = LaunchErrorResponse::from(LaunchError::RuntimeFailure(cause.clone()));
    assert_eq!(response.error, cause.to_string());
    assert_eq!(
        serde_json::to_value(response.code).unwrap(),
        serde_json::json!("runtime_unavailable")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn play_starts_nothing_until_an_account_is_chosen() {
    let (_root, coordinator, id) = launch_fixture().await;
    let preflight = crate::accounts::model::AccountId::offline("Preflight");
    coordinator.accounts.remove(&preflight).unwrap();
    let mut request = request();
    request.instance_id = id;
    let refused = coordinator.launch(request).await;
    assert_eq!(refused.unwrap_err(), LaunchError::NoAccount);
    assert!(coordinator.sessions.snapshots().is_empty());
    coordinator
        .tasks
        .shutdown(std::time::Duration::from_secs(3))
        .await
        .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_mod_starts_only_if_it_is_clean() {
    use crate::guard::tests::{bad, guard, link};

    let (root, mut coordinator, id) = launch_fixture().await;
    coordinator.guard = Some(guard());
    let admitted = coordinator.instances.admit_read(&id).unwrap();
    let game = admitted.game_directory();
    let mut instance = admitted.record().clone();
    instance.loader_key = "fabric".into();
    let mods = game.read_projection().unwrap().join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let elsewhere = root.path().join("elsewhere.jar");
    std::fs::write(&elsewhere, crate::testing::zip(&[("a", b"clean")])).unwrap();
    link(&elsewhere, &mods.join("linked.jar"));
    let found = coordinator.admitted_mods(&instance, game).await;
    assert!(found.unwrap().is_none());
    std::fs::write(&elsewhere, bad(b"")).unwrap();
    let found = coordinator.admitted_mods(&instance, game).await;
    assert_eq!(found.map(drop), Err(LaunchError::UncheckedMods));
    std::fs::rename(&elsewhere, mods.join("bad.jar")).unwrap();
    std::fs::remove_file(mods.join("linked.jar")).unwrap();
    let found = coordinator.admitted_mods(&instance, game).await;
    assert_eq!(found.map(drop), Err(LaunchError::DangerousMods));
}

#[cfg(unix)]
#[tokio::test]
async fn without_a_sign_in_a_player_gets_into_their_own_worlds_only() {
    use crate::accounts::microsoft::MinecraftProfile;

    const PLAYER: &str = "12345678123442348234123456789abc";
    let (_root, coordinator, _id) = launch_fixture().await;
    let profile = MinecraftProfile::fixture(PLAYER, "SavedPlayer");
    let account = coordinator.auth.login_fixture(profile).await;
    let to = |quick_play| LaunchRequest {
        quick_play,
        ..request()
    };
    let server = to(Some(QuickPlay::Server {
        address: "example.org".into(),
    }));
    let world = to(Some(QuickPlay::World {
        name: "Valley".into(),
    }));
    let sign_in = async |request| coordinator.signed_in(account.clone(), request).await;
    let (auth, secrets, expires_at) = sign_in(&server).await.unwrap();
    assert_eq!(secrets, [auth.access_token]);
    assert!(expires_at.is_some());

    coordinator.auth.expired_fixture(&account.id);
    let menu = to(None);
    for request in [&menu, &world] {
        let (auth, secrets, expires_at) = sign_in(request).await.unwrap();
        assert_eq!((&*auth.uuid, &*auth.player_name), (PLAYER, "SavedPlayer"));
        assert_eq!(auth.access_token, NO_TOKEN);
        assert!(secrets.is_empty() && expires_at.is_none());
    }
    let refused = sign_in(&server).await.map(drop);
    assert_eq!(refused, Err(LaunchError::OnlineAccountUnavailable));

    coordinator.auth.unowned_fixture(&account);
    let refused = sign_in(&menu).await.map(drop);
    assert_eq!(refused, Err(LaunchError::OnlineAccountUnavailable));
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
    let mut admitted_retention = None;
    let journey = std::panic::AssertUnwindSafe(async {
        std::fs::write(root.path().join("probe-release"), b"release").unwrap();
        let admitted = coordinator.instances.admit_to_play(&id).unwrap();
        admitted_retention = Some(admitted.clone());
        let cancellation = CancellationToken::new();
        let mut request = request();
        request.instance_id = id.clone();
        let prepared = coordinator
            .prepare(
                admitted,
                &request,
                &cancellation,
                &native_retention,
                super::super::session::LaunchAttemptTelemetry::started(None, "vanilla"),
                None,
            )
            .await
            .unwrap();
        let selection = prepared
            .stages
            .iter()
            .find(|stage| stage.stage == "runtime_selection")
            .unwrap();
        assert_eq!(selection.fallback_reason.as_deref(), Some("disabled"));
        // The player's own Java is looked at once, after the checked version says what it
        // needs.
        let stages = prepared
            .stages
            .iter()
            .map(|stage| stage.stage.as_str())
            .collect::<Vec<_>>();
        for stage in [
            "admission",
            "capture",
            "installation",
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
        let command = &prepared.command;
        assert!(command.delivery.is_none());
        assert!(command.natives.is_empty());
        assert!(!command.args().iter().any(|arg| {
            [
                "-Djna.nounpack=",
                "-Dorg.lwjgl.librarypath=",
                "-Dorg.lwjgl.util.NoHashChecks",
                "-javaagent:",
            ]
            .iter()
            .any(|key| arg.starts_with(key))
        }));
        // The heap on the command is the one that is reserved.
        let xmx = prepared
            .command
            .args()
            .iter()
            .find_map(|arg| {
                arg.strip_prefix("-Xmx")?
                    .strip_suffix('M')?
                    .parse::<i32>()
                    .ok()
            })
            .unwrap();
        assert_eq!(prepared.scenario.requested_memory_mb, Some(xmx));
        assert_eq!(prepared.memory.activity.reserved_mib(), xmx as u64);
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
    drop(admitted_retention);
    let tasks = std::panic::AssertUnwindSafe(coordinator.tasks.shutdown(Duration::from_secs(3)))
        .catch_unwind()
        .await;
    let verification = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(released.is_ok());
        assert!(
            matches!(native_cleanup, Ok(true)),
            "native effects did not settle"
        );
        assert!(matches!(tasks, Ok(Ok(()))), "tasks did not join");
        assert!(coordinator.tasks.is_idle());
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
        let cancellation = CancellationToken::new();
        let mut request = request();
        request.instance_id = id;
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
            telemetry,
            None,
        );
        tokio::pin!(preparation);
        // The only worker is held, so ready_version can't finish during this
        // poll.
        let first =
            std::future::poll_fn(|context| Poll::Ready(preparation.as_mut().poll(context))).await;
        let was_pending = first.is_pending();
        let changed = coordinator.accounts.add_offline("Elsewhere");
        let released = release.send(());
        let blocker = blocker.await;
        let result = match first {
            Poll::Pending => preparation.await,
            Poll::Ready(result) => result,
        };
        let result = result.map(drop);
        let natives = native_retention.lock().unwrap().clone();
        super::super::prepare::settle_natives(natives).await;
        let tasks = coordinator.tasks.shutdown(Duration::from_secs(3)).await;

        assert!(
            started.is_ok() && was_pending,
            "preparation did not await installation readiness"
        );
        changed.unwrap();
        released.unwrap();
        blocker.unwrap().unwrap();
        tasks.unwrap();
        assert_eq!(result, Err(LaunchError::AccountChanged));
    });
}

pub(super) fn request() -> LaunchRequest {
    LaunchRequest {
        instance_id: InstanceId::new(),
        quick_play: None,
        version_id: None,
        client_started_at_ms: None,
        intent_key: Some(uuid::Uuid::new_v4().to_string()),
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
