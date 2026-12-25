use super::*;
use axial_app::{
    content::{
        model::{CanonicalId, ProviderId},
        packs::{PackArchive, ResolvedPack},
    },
    instances::{
        create::{CreateInstanceRequest, CreateTarget},
        delete::{DeleteIntent, DeletionError, DeletionStatus},
        model::{InstanceError, InstanceLifecycle},
    },
    library::{AdmissionState, LibraryMode},
    storage::{
        StorageError,
        rusqlite::{self, types::Value as SqlValue},
    },
};
use serde_json::{Value, json};

fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

fn select(root: &Path, external: &Path, library_id: LibraryId) {
    fs::write(
        root.join("library.json"),
        serde_json::to_vec(&json!({
            "mode":"existing", "library_id":library_id.to_string(), "path":external,
        }))
        .unwrap(),
    )
    .unwrap();
}

async fn get(services: &DesktopServices, route: &str) -> reqwest::Response {
    let bootstrap = services.server.bootstrap();
    reqwest::Client::new()
        .get(format!("{}/api/v1/{route}", bootstrap.base_url))
        .header(transport::CAPABILITY_HEADER, bootstrap.capability)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn external_selection_precedes_instance_composition_and_survives_reopen() {
    let temporary = temporary();
    let root = temporary.path().join("replacement");
    let external = temporary.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("keep.txt"), b"unrelated payload").unwrap();
    let initial = start_in_profile(root.clone(), None).await.unwrap();
    initial.server.shutdown().await.unwrap();
    drop(initial);
    let library_id = LibraryId::new();
    select(&root, &external, library_id);
    let services = start_in_profile(root.clone(), None).await.unwrap();
    let pin = services.library.admit().unwrap();
    assert_eq!(pin.library_id(), library_id);
    assert_eq!(pin.read_projection().unwrap(), external);
    assert_eq!(
        services.library.snapshot().current.unwrap().mode,
        LibraryMode::Existing
    );
    drop(pin);
    let status: Value = get(&services, "status")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["setup_required"], false);
    let target = CreateTarget::loader_for_tests(
        axial_minecraft::LoaderComponentId::Fabric,
        "1.21.1",
        "0.16.9",
    )
    .unwrap();
    let instance = services
        .instances
        .create(
            CreateInstanceRequest {
                name: "External instance".into(),
                selection_id: target.selection_id().to_owned(),
                ..Default::default()
            },
            target,
            services
                .instances
                .creation_admission_for_tests()
                .await
                .unwrap(),
        )
        .unwrap()
        .join()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        services
            .instances
            .registry()
            .get_live(&instance.id)
            .unwrap()
            .library_id,
        library_id.to_string()
    );
    assert!(!root.join("instances").exists());
    assert!(external.join("instances").is_dir());
    services.server.shutdown().await.unwrap();
    drop(services);
    let reopened = start_in_profile(root, None).await.unwrap();
    assert_eq!(reopened.library.admit().unwrap().library_id(), library_id);
    let instances: Value = get(&reopened, "instances")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(instances["instances"][0]["id"], instance.id.as_str());
    assert_eq!(
        fs::read(external.join("keep.txt")).unwrap(),
        b"unrelated payload"
    );
    reopened.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_selected_library_never_creates_or_falls_back_to_managed() {
    let temporary = temporary();
    let root = temporary.path().join("replacement");
    let external = temporary.path().join("missing");
    let initial = start_in_profile(root.clone(), None).await.unwrap();
    initial.server.shutdown().await.unwrap();
    drop(initial);
    select(&root, &external, LibraryId::new());
    let services = start_in_profile(root.clone(), None).await.unwrap();
    assert_eq!(
        services.library.snapshot().admission,
        AdmissionState::Unavailable
    );
    assert!(services.library.snapshot().current.is_none());
    assert!(!external.exists());
    assert!(!root.join("instances").exists());
    let status: Value = get(&services, "status")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["setup_required"], false);
    assert!(
        status["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning
                .as_str()
                .unwrap()
                .contains("external library is unavailable"))
    );
    for route in ["versions", "instances"] {
        assert_eq!(
            get(&services, route).await.status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );
    }
    let bootstrap = services.server.bootstrap();
    assert_eq!(
        reqwest::Client::new()
            .post(format!("{}/api/v1/setup/init", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, bootstrap.capability)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(services.library.admit_application_root().is_ok());
    services.server.shutdown().await.unwrap();
    assert!(!external.exists());
}

#[tokio::test]
async fn invalid_library_selection_refuses_startup_and_preserves_configuration() {
    let temporary = temporary();
    let root = temporary.path().join("replacement");
    let initial = start_in_profile(root.clone(), None).await.unwrap();
    initial.server.shutdown().await.unwrap();
    drop(initial);
    let bytes = br#"{"mode":"existing","library_id":"00000000-0000-0000-0000-000000000000","path":"relative"}"#;
    fs::write(root.join("library.json"), bytes).unwrap();
    let failure = match start_in_profile(root.clone(), None).await {
        Ok(services) => {
            services.server.shutdown().await.unwrap();
            panic!("invalid selection started");
        }
        Err(failure) => failure,
    };
    assert!(failure.try_preserve().is_ok());
    assert_eq!(fs::read(root.join("library.json")).unwrap(), bytes);
}

const PENDING_INSTANCE_PROFILE: &str = "AXIAL_TEST_PENDING_INSTANCE_PROFILE";
const PENDING_INSTANCE_DELETE: &str = "AXIAL_TEST_PENDING_INSTANCE_DELETE";
const PENDING_INSTANCE_EXIT: i32 = 79;

fn instance_intent_evidence(storage: &MetadataStore) -> [Vec<Vec<SqlValue>>; 3] {
    [
        "SELECT * FROM instances ORDER BY rowid",
        "SELECT * FROM instance_creations ORDER BY rowid",
        "SELECT * FROM instance_deletions ORDER BY rowid",
    ]
    .map(|query| {
        storage
            .read(|db| -> Result<_, StorageError> {
                let mut statement = db.prepare(query)?;
                let columns = statement.column_count();
                Ok(statement
                    .query_map([], |row| {
                        (0..columns).map(|column| row.get(column)).collect()
                    })?
                    .collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap()
    })
}

#[tokio::test]
async fn interrupted_external_creation_blocks_update_but_allows_preserved_exit() {
    disconnected_instance_intent(false).await;
}

#[tokio::test]
async fn interrupted_external_deletion_blocks_update_but_allows_preserved_exit() {
    disconnected_instance_intent(true).await;
}

async fn disconnected_instance_intent(deletion: bool) {
    use std::io::{Read, Seek, SeekFrom};

    let temporary = temporary();
    let profile = admit_profile(&temporary.path().join("replacement")).unwrap();
    let root = profile.root;
    let external = temporary.path().join("external");
    fs::create_dir(&external).unwrap();
    assert_eq!(fs::canonicalize(&external).unwrap(), external);
    fs::write(external.join("keep.txt"), b"unrelated payload").unwrap();
    let library_id = LibraryId::new();
    select(&root, &external, library_id);
    let selection = fs::read(root.join("library.json")).unwrap();
    let profile_identity = fs::read(root.join(PROFILE_MARKER)).unwrap();
    let mut output = tempfile::tempfile().unwrap();
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "library_tests::pending_external_instance_exit_helper",
            "--ignored",
            "--nocapture",
        ])
        .env(PENDING_INSTANCE_PROFILE, &root)
        .env(PENDING_INSTANCE_DELETE, if deletion { "1" } else { "0" })
        .stdout(output.try_clone().unwrap())
        .stderr(output.try_clone().unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(60), child.wait()).await;
    if result.is_err() {
        child.kill().await.unwrap();
        child.wait().await.unwrap();
    }
    output
        .seek(SeekFrom::Start(
            output.metadata().unwrap().len().saturating_sub(4096),
        ))
        .unwrap();
    let mut tail = String::new();
    output.read_to_string(&mut tail).unwrap();
    assert_eq!(
        result.expect(&tail).unwrap().code(),
        Some(PENDING_INSTANCE_EXIT),
        "{tail}"
    );

    let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
    let evidence = instance_intent_evidence(&storage);
    storage
        .transaction(|db| -> Result<(), StorageError> {
            db.execute_batch("DROP TRIGGER refuse_instance_publication;")?;
            Ok(())
        })
        .unwrap();
    let registry = axial_app::instances::directory::Registry::new(storage.clone());
    let pending = registry.pending().unwrap();
    assert_eq!(pending.len(), 1);
    let record = &pending[0];
    assert_eq!(record.library_id, library_id.to_string());
    assert_eq!(
        record.lifecycle,
        if deletion {
            InstanceLifecycle::Deleting
        } else {
            InstanceLifecycle::Reserved
        }
    );
    let payload = external.join("instances").join(&record.directory_name);
    let observer = match axial_fs::RootSession::acquire(temporary.path()) {
        axial_fs::RootSessionAcquireOutcome::Acquired(observer) => observer,
        other => panic!("fixture identity observation failed: {other:?}"),
    };
    let identity = |path: &Path| {
        observer
            .admit_absolute_directory(path)
            .unwrap()
            .identity()
            .unwrap()
            .filesystem_identity()
    };
    let external_identity = identity(&external);
    let payload_identity = identity(&payload);
    assert_eq!(
        fs::read(payload.join("saves/keep.txt")).unwrap(),
        b"instance payload"
    );
    let disconnected = temporary.path().join("disconnected");
    fs::rename(&external, &disconnected).unwrap();
    let payload = disconnected.join("instances").join(&record.directory_name);
    drop(registry);
    drop(storage);

    let services = start_in_profile(root.clone(), None).await.unwrap();
    assert_eq!(services.profile_root, root);
    assert_eq!(
        services.library.snapshot().admission,
        AdmissionState::Unavailable
    );
    assert!(services.library.snapshot().current.is_none());
    assert_eq!(
        instance_intent_evidence(services.instances.registry().storage()),
        evidence
    );
    assert!(services.instances.has_pending_intents());
    assert!(!services.instances.has_unsettled_effects());
    let pending_deletions = services.instances.pending_deletions().unwrap();
    assert_eq!(pending_deletions.len(), usize::from(deletion));
    assert!(services.server.recovery().ensure_reset_allowed().is_err());
    assert!(!services.server.is_shutdown_settled());
    assert!(get(&services, "status").await.status().is_success());
    assert_eq!(
        get(&services, "instances").await.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    services.server.shutdown().await.unwrap();
    assert!(services.server.is_shutdown_settled());
    assert_eq!(
        instance_intent_evidence(services.instances.registry().storage()),
        evidence
    );
    assert_eq!(fs::read(root.join("library.json")).unwrap(), selection);
    assert_eq!(
        fs::read(root.join(PROFILE_MARKER)).unwrap(),
        profile_identity
    );
    assert_eq!(identity(&disconnected), external_identity);
    assert_eq!(identity(&payload), payload_identity);
    assert_eq!(
        fs::read(payload.join("saves/keep.txt")).unwrap(),
        b"instance payload"
    );
    assert_eq!(
        fs::read(disconnected.join("keep.txt")).unwrap(),
        b"unrelated payload"
    );
    assert!(!external.exists());
    assert!(!root.join("instances").exists());
    drop(services);

    fs::rename(&disconnected, &external).unwrap();
    let recovered = start_in_profile(root.clone(), None).await.unwrap();
    let pin = recovered.library.admit().unwrap();
    assert_eq!(pin.library_id(), library_id);
    assert_eq!(pin.read_projection().unwrap(), external);
    drop(pin);
    assert_eq!(
        recovered.library.snapshot().current.unwrap().mode,
        LibraryMode::Existing
    );
    assert!(!recovered.instances.has_pending_intents());
    assert!(!recovered.instances.has_unsettled_effects());
    let live = recovered
        .instances
        .registry()
        .get_live(&record.instance.id)
        .unwrap();
    assert_eq!(live.library_id, library_id.to_string());
    assert_eq!(live.directory_name, record.directory_name);
    if deletion {
        assert_eq!(
            recovered
                .instances
                .deletion_status(pending_deletions[0].operation_id)
                .unwrap()
                .status,
            DeletionStatus::Aborted
        );
    }
    assert!(recovered.server.recovery().ensure_reset_allowed().is_ok());
    let instances: Value = get(&recovered, "instances")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(instances["instances"][0]["id"], record.instance.id.as_str());
    recovered.server.shutdown().await.unwrap();
    let payload = external.join("instances").join(&record.directory_name);
    assert_eq!(identity(&external), external_identity);
    assert_eq!(identity(&payload), payload_identity);
    assert_eq!(
        fs::read(payload.join("saves/keep.txt")).unwrap(),
        b"instance payload"
    );
    assert_eq!(
        fs::read(external.join("keep.txt")).unwrap(),
        b"unrelated payload"
    );
    assert_eq!(fs::read(root.join("library.json")).unwrap(), selection);
    assert_eq!(
        fs::read(root.join(PROFILE_MARKER)).unwrap(),
        profile_identity
    );
    assert!(!root.join("instances").exists());
    assert!(matches!(
        observer.revoke(),
        axial_fs::RootRevokeOutcome::Revoked
    ));
}

#[tokio::test]
#[ignore = "subprocess helper exiting after an injected instance publication refusal"]
async fn pending_external_instance_exit_helper() {
    let root = PathBuf::from(std::env::var_os(PENDING_INSTANCE_PROFILE).unwrap());
    assert_eq!(fs::canonicalize(&root).unwrap(), root);
    let deletion = std::env::var(PENDING_INSTANCE_DELETE).unwrap() == "1";
    let services = start_in_profile(root.clone(), None).await.unwrap();
    let selection: Value =
        serde_json::from_slice(&fs::read(root.join("library.json")).unwrap()).unwrap();
    let pin = services.library.admit().unwrap();
    let external = pin.read_projection().unwrap();
    assert_eq!(
        pin.library_id().to_string(),
        selection["library_id"].as_str().unwrap()
    );
    assert_eq!(external, PathBuf::from(selection["path"].as_str().unwrap()));
    drop(pin);
    let storage = services.instances.registry().storage();
    let refuse_publication = |sql: &str| {
        storage
            .transaction(|db| -> Result<(), StorageError> {
                db.execute_batch(sql)?;
                Ok(())
            })
            .unwrap();
    };
    if !deletion {
        refuse_publication(
            "CREATE TRIGGER refuse_instance_publication BEFORE UPDATE ON instance_creations WHEN NEW.phase='complete' BEGIN SELECT RAISE(ABORT, 'injected creation publication refusal'); END;",
        );
    }
    let target = CreateTarget::loader_for_tests(
        axial_minecraft::LoaderComponentId::Fabric,
        "1.21.1",
        "0.16.9",
    )
    .unwrap();
    let created = services
        .instances
        .create(
            CreateInstanceRequest {
                name: "Interrupted external instance".into(),
                selection_id: target.selection_id().to_owned(),
                ..Default::default()
            },
            target,
            services
                .instances
                .creation_admission_for_tests()
                .await
                .unwrap(),
        )
        .unwrap()
        .join()
        .await
        .unwrap();
    let id = if deletion {
        created.unwrap().id
    } else {
        assert!(
            matches!(created, Err(InstanceError::Storage(StorageError::Sqlite(rusqlite::Error::SqliteFailure(_, Some(message))))) if message == "injected creation publication refusal")
        );
        let pending = services.instances.pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].phase, "published");
        pending[0].instance_id.clone()
    };
    let record = services.instances.registry().get_record(&id).unwrap();
    let phase: String = storage
        .read(|db| -> Result<_, StorageError> {
            Ok(db.query_row(
                "SELECT phase FROM instance_creations WHERE instance_id=?1",
                [id.as_str()],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(phase, if deletion { "complete" } else { "published" });
    let payload = external.join("instances").join(&record.directory_name);
    assert!(
        !external
            .join("instances")
            .join(format!("stage-{id}"))
            .exists()
    );
    assert!(payload.join("mods").is_dir());
    fs::write(payload.join("saves/keep.txt"), b"instance payload").unwrap();
    if deletion {
        refuse_publication(
            "CREATE TRIGGER refuse_instance_publication BEFORE UPDATE ON instance_deletions WHEN NEW.phase IN ('committed','aborted') BEGIN SELECT RAISE(ABORT, 'injected deletion publication refusal'); END;",
        );
        let operation = uuid::Uuid::new_v4();
        assert!(
            matches!(services.instances.delete(&id, DeleteIntent::DeleteFiles, operation).unwrap().join().await.unwrap(), Err(DeletionError::Storage(StorageError::Sqlite(rusqlite::Error::SqliteFailure(_, Some(message))))) if message == "injected deletion publication refusal")
        );
        let pending = services.instances.pending_deletions().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].operation_id, operation);
        assert_eq!(pending[0].instance_id, id);
        assert_eq!(pending[0].intent, DeleteIntent::DeleteFiles);
        assert_eq!(pending[0].status, DeletionStatus::PendingRestore);
        assert!(
            !external
                .join("instances")
                .join(format!("deleted-{operation}"))
                .exists()
        );
    }
    assert_eq!(
        fs::read(payload.join("saves/keep.txt")).unwrap(),
        b"instance payload"
    );
    assert!(services.instances.has_pending_intents());
    assert!(services.instances.has_unsettled_effects());
    assert!(services.server.recovery().ensure_reset_allowed().is_err());
    // The injected database refusal retains the effect; this later exit loses its owner.
    std::process::exit(PENDING_INSTANCE_EXIT);
}

const INTERRUPTED_CONTENT_PROFILE: &str = "AXIAL_TEST_INTERRUPTED_CONTENT_PROFILE";
const INTERRUPTED_CONTENT_QUEUED: &str = "AXIAL_TEST_INTERRUPTED_CONTENT_QUEUED";
const INTERRUPTED_CONTENT_EXIT: i32 = 42;

fn override_pack() -> ResolvedPack {
    let mut archive = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    let index = json!({
        "name":"Interrupted content fixture",
        "dependencies":{"minecraft":"1.21.1", "fabric-loader":"0.16.9"},
        "files":[],
    });
    for (path, bytes) in [
        (
            "modrinth.index.json",
            serde_json::to_vec(&index).unwrap().as_slice(),
        ),
        ("overrides/config/added.txt", b"added"),
    ] {
        archive
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(bytes).unwrap();
    }
    ResolvedPack {
        canonical_id: CanonicalId::for_project(ProviderId::Modrinth, "fixture-pack"),
        version_id: "fixture-v1".into(),
        name: "Interrupted content fixture".into(),
        archive: PackArchive::read(archive.finish().unwrap().into_inner()).unwrap(),
    }
}

/// The app dies once while a pack is put in place, and once when a removal from
/// the queue is done but still recorded. Neither may outlast the next start.
#[tokio::test]
async fn startup_ends_a_content_change_that_an_exit_interrupted() {
    for queued in [false, true] {
        let temporary = temporary();
        let root = admit_profile(&temporary.path().join("replacement"))
            .unwrap()
            .root;
        let child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "library_tests::interrupted_content_exit_helper",
                "--ignored",
                "--nocapture",
            ])
            .env(INTERRUPTED_CONTENT_PROFILE, &root)
            .env(INTERRUPTED_CONTENT_QUEUED, queued.to_string())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(Duration::from_secs(60), child)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(INTERRUPTED_CONTENT_EXIT),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
        let record = axial_app::instances::directory::Registry::new(storage.clone())
            .list()
            .unwrap()
            .remove(0);
        let id = record.instance.id;
        assert!(axial_app::content::install::has_pending(&storage, &id).unwrap());
        drop(storage);

        let services = start_in_profile(root.clone(), None).await.unwrap();
        assert!(!services.content_mutations.has_unsettled_effects());
        assert!(services.instances.directories().admit(&id).is_ok());
        assert!(services.installs.snapshot().active.is_none());
        assert!(
            get(&services, &format!("instances/{id}/content"))
                .await
                .status()
                .is_success()
        );
        assert!(
            services
                .content_mutations
                .installed(&id)
                .unwrap()
                .is_empty()
        );
        // Removing a pack leaves its files; undoing its installation does not.
        let added = root.join("instances").join(record.directory_name);
        assert_eq!(added.join("config/added.txt").exists(), queued);
        services.server.shutdown().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "subprocess helper that exits in the middle of a content change"]
async fn interrupted_content_exit_helper() {
    let root = PathBuf::from(std::env::var_os(INTERRUPTED_CONTENT_PROFILE).unwrap());
    let queued = std::env::var(INTERRUPTED_CONTENT_QUEUED).unwrap() == "true";
    let services = start_in_profile(root.clone(), None).await.unwrap();
    let target = CreateTarget::loader_for_tests(
        axial_minecraft::LoaderComponentId::Fabric,
        "1.21.1",
        "0.16.9",
    )
    .unwrap();
    let instance = services
        .instances
        .create(
            CreateInstanceRequest {
                name: "Interrupted content instance".into(),
                selection_id: target.selection_id().to_owned(),
                ..Default::default()
            },
            target,
            services
                .instances
                .creation_admission_for_tests()
                .await
                .unwrap(),
        )
        .unwrap()
        .join()
        .await
        .unwrap()
        .unwrap();
    let storage = services.instances.registry().storage();
    if !queued {
        let record = services
            .instances
            .registry()
            .get_record(&instance.id)
            .unwrap();
        axial_minecraft::managed_path::ManagedContentTransactionRoot::before_manifest_revalidation_for_test(
            &root.join("instances").join(record.directory_name),
            || std::process::exit(INTERRUPTED_CONTENT_EXIT),
        )
        .unwrap();
    }
    let service =
        ContentService::new(ProviderClient::new(ClientConfig::default()).unwrap()).unwrap();
    services
        .content_mutations
        .install_pack(&service, &instance.id, override_pack(), true)
        .unwrap()
        .join()
        .await
        .unwrap()
        .unwrap();
    storage.transaction(|db| -> Result<(), StorageError> {
        db.execute_batch("CREATE TRIGGER keep_the_record BEFORE DELETE ON content_batches BEGIN SELECT RAISE(ABORT, 'kept'); END;")?;
        Ok(())
    }).unwrap();
    let bootstrap = services.server.bootstrap();
    let response = reqwest::Client::new()
        .post(format!(
            "{}/api/v1/instances/{}/content/uninstall",
            bootstrap.base_url, instance.id
        ))
        .header(transport::CAPABILITY_HEADER, bootstrap.capability)
        .json(&json!({"canonical_ids":["modrinth:fixture-pack"]}))
        .send()
        .await
        .unwrap();
    let response: Value = response.error_for_status().unwrap().json().await.unwrap();
    let id = response["started_install"]["install_id"].as_str().unwrap();
    let (_, mut changes) = services.installs.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        while services.installs.status(id).unwrap().view_model.phase_id != "settlement_required" {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    storage
        .transaction(|db| -> Result<(), StorageError> {
            db.execute_batch("DROP TRIGGER keep_the_record;")?;
            Ok(())
        })
        .unwrap();
    std::process::exit(INTERRUPTED_CONTENT_EXIT);
}

async fn startup_failure(root: &Path) -> StartupError {
    match start_in_profile(root.to_path_buf(), None).await {
        Err(failure) => failure,
        Ok(services) => {
            services.server.shutdown().await.unwrap();
            panic!("an unknown launch binding must block service startup");
        }
    }
}

#[tokio::test]
async fn unknown_launch_binding_blocks_before_runtime_recovery_and_can_be_preserved() {
    use axial_app::{launch::coordinator::INTENT_MIGRATION, storage::rusqlite::params};

    for malformed in [false, true] {
        let temporary = temporary();
        let root = temporary.path().join("profile");
        admit_profile(&root).unwrap();
        let marker = fs::read(root.join(PROFILE_MARKER)).unwrap();
        fs::write(root.join("keep.txt"), b"profile user data").unwrap();
        fs::create_dir(root.join("worlds")).unwrap();
        fs::write(root.join("worlds/world.dat"), b"nested user data").unwrap();
        let key = uuid::Uuid::new_v4().to_string();
        let payload = if malformed {
            b"invalid launch record".to_vec()
        } else {
            serde_json::to_vec(&serde_json::json!({
                "request": {"instance_id": uuid::Uuid::new_v4().to_string(), "intent_key": key},
                "context": null,
                "session_id": uuid::Uuid::new_v4().to_string()
            }))
            .unwrap()
        };
        let storage = MetadataStore::open(root.join("metadata.sqlite")).unwrap();
        storage.migrate(&[INTENT_MIGRATION]).unwrap();
        storage
            .transaction(|tx| -> Result<(), StorageError> {
                tx.execute(
                    "INSERT INTO launch_intents(intent_key,payload,state) VALUES(?1,?2,'accepted')",
                    params![key, payload],
                )?;
                Ok(())
            })
            .unwrap();
        drop(storage);

        let failure = startup_failure(&root).await;
        assert!(!root.join("runtime").exists());
        failure
            .try_preserve()
            .expect("unknown launch does not trap startup preservation");
        assert_eq!(fs::read(root.join(PROFILE_MARKER)).unwrap(), marker);
        assert_eq!(
            fs::read(root.join("keep.txt")).unwrap(),
            b"profile user data"
        );
        assert_eq!(
            fs::read(root.join("worlds/world.dat")).unwrap(),
            b"nested user data"
        );
        let storage = MetadataStore::open(root.join("metadata.sqlite")).unwrap();
        let persisted: Vec<u8> = storage
            .read(|db| -> Result<_, StorageError> {
                Ok(db.query_row(
                    "SELECT payload FROM launch_intents WHERE intent_key=?1",
                    [&key],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(persisted, payload);
        drop(storage);
        startup_failure(&root)
            .await
            .try_preserve()
            .expect("repeat startup remains preservable");
    }
}
