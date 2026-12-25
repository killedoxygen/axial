use super::*;
use axial_app::{
    content::{
        model::{CanonicalId, ProviderId},
        packs::{PackArchive, ResolvedPack},
    },
    instances::create::{CreateInstanceRequest, CreateTarget},
    storage::StorageError,
};
use serde_json::{Value, json};

fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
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
