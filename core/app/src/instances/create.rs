//! Creates an instance. Its record is there first, but nobody sees it yet. Then a
//! private folder is filled and gets its name in one move, and the record says so.
//! After an exit a folder with its name is a finished instance; everything else
//! goes.

use super::{
    copy::check_cancel,
    directory::{InstanceDirectories, Registry, bring_back, instances_folder, open_folder},
    model::{
        Instance, InstanceError, InstanceId, InstanceRecord, InstanceResult, JavaSelection,
        validate_label, validate_name,
    },
};
use crate::{
    library::GenerationPin,
    settings::InstanceSettings,
    storage::{Migration, rusqlite::params},
    tasks::{CancellationToken, ExclusionLease, TaskHandle, TaskOwner},
    telemetry::{Telemetry, TelemetryEvent, TelemetryLoader},
};
use axial_fs::{EntryKind, REMOVED, UNFINISHED, flush, list, move_new, remove_tree};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path, sync::Arc};
use ts_rs::TS;

pub(crate) const INITIAL_DIRECTORIES: [&str; 7] = [
    "mods",
    "saves",
    "resourcepacks",
    "shaderpacks",
    "config",
    "screenshots",
    "logs",
];

pub const MIGRATION: Migration = Migration {
    id: "instance_setups.v1",
    sql: "CREATE TABLE instance_setups (
        instance_id TEXT PRIMARY KEY NOT NULL,
        plan_id TEXT NOT NULL UNIQUE,
        request_json TEXT NOT NULL,
        phase TEXT NOT NULL CHECK(phase IN ('pending','complete'))
    );",
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct CreateInstanceRequest {
    pub name: String,
    pub selection_id: String,
    #[serde(default)]
    pub icon: String,
    pub art_seed: Option<u32>,
    pub max_memory_mb: Option<i32>,
    pub min_memory_mb: Option<i32>,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub jvm_preset_id: Option<String>,
    pub auto_optimize: Option<bool>,
}

/// Constructed by setup only after provider/installed-version validation.
#[derive(Clone, Debug)]
pub struct CreateTarget {
    pub(crate) selection_id: String,
    pub(crate) version_id: String,
    pub(crate) minecraft_version: String,
    pub(crate) loader_key: String,
}

impl CreateTarget {
    #[cfg(any(test, feature = "test-support"))]
    pub fn loader_for_tests(
        component_id: axial_minecraft::LoaderComponentId,
        minecraft_version: &str,
        loader_version: &str,
    ) -> InstanceResult<Self> {
        let version_id = axial_minecraft::installed_version_id_for(
            component_id,
            minecraft_version,
            loader_version,
        )
        .map_err(|_| InstanceError::InvalidInput)?;
        Ok(Self {
            selection_id: format!(
                "loader_build|{}|{}",
                component_id.short_key(),
                axial_minecraft::build_id_for(component_id, minecraft_version, loader_version),
            ),
            version_id,
            minecraft_version: minecraft_version.to_owned(),
            loader_key: component_id.short_key().to_owned(),
        })
    }

    pub fn selection_id(&self) -> &str {
        &self.selection_id
    }
    pub fn version_id(&self) -> &str {
        &self.version_id
    }
    pub fn minecraft_version(&self) -> &str {
        &self.minecraft_version
    }
    pub fn loader_key(&self) -> &str {
        &self.loader_key
    }
}

#[derive(Clone)]
pub(crate) struct SetupIntent {
    pub plan_id: String,
    pub request_json: String,
    /// A file-imported pack archive, stored in the instance before it becomes
    /// visible so an interrupted setup can resume from the same bytes.
    pub archive: Option<Arc<[u8]>>,
}

/// An instance another launcher made, ready to be created here.
pub(crate) struct ImportedInstance {
    pub name: String,
    pub settings: InstanceSettings,
    pub last_played_at: String,
    pub payload: crate::import::payload::Payload,
}

/// What an unpublished instance is filled with.
pub(crate) enum Contents {
    New,
    Duplicate(super::directory::RegisteredInstance),
    Import(crate::import::payload::Payload),
}

#[derive(Clone)]
pub struct InstanceService {
    pub(crate) directories: InstanceDirectories,
    pub(crate) tasks: TaskOwner,
    telemetry: Option<Arc<Telemetry>>,
}

impl InstanceService {
    pub fn new(directories: InstanceDirectories, tasks: TaskOwner) -> Self {
        Self {
            directories,
            tasks,
            telemetry: None,
        }
    }

    pub fn with_telemetry(mut self, telemetry: Arc<Telemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn directories(&self) -> &InstanceDirectories {
        &self.directories
    }
    pub fn registry(&self) -> &Registry {
        self.directories.registry()
    }

    /// The library, and an instance that nobody else uses.
    pub(super) fn reserve(
        &self,
        id: &InstanceId,
    ) -> InstanceResult<(GenerationPin, ExclusionLease)> {
        let pin = self
            .directories
            .library()
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        Ok((pin, self.lease(id)?))
    }

    fn lease(&self, id: &InstanceId) -> InstanceResult<ExclusionLease> {
        self.directories
            .exclusions()
            .try_acquire([id.as_str()], [])
            .map_err(|_| InstanceError::Busy)
    }

    /// Ends what an exit interrupted, before anything uses an instance.
    pub fn recover(&self) -> InstanceResult<()> {
        let pin = self
            .directories
            .library()
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        let instances = instances_folder(&pin)?;
        let entries = match list(&instances) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            entries => entries?,
        };
        let folders: Vec<String> = entries
            .into_iter()
            .filter(|(_, kind)| *kind == EntryKind::Directory)
            .filter_map(|(name, _)| name.into_string().ok())
            .collect();
        for record in self.registry().pending()? {
            if folders
                .iter()
                .any(|name| name == record.instance.id.as_str())
            {
                self.commit(&record)?;
            } else {
                self.abandon(&record)?;
            }
        }
        let mut result = Ok(());
        for name in folders {
            let folder = instances.join(&name);
            let ended = if name.starts_with(UNFINISHED) {
                remove_tree(&folder)
            } else if let Some(id) = name.strip_prefix(REMOVED) {
                match id.parse().and_then(|id| self.registry().get_record(&id)) {
                    Ok(record) => bring_back(&instances, &record.instance.id),
                    Err(InstanceError::NotFound) => remove_tree(&folder),
                    Err(error) => return Err(error),
                }
            } else {
                Ok(())
            };
            if let Err(error) = ended {
                result = Err(error.into());
            }
        }
        result
    }

    pub fn create(
        &self,
        request: CreateInstanceRequest,
        target: CreateTarget,
        pin: GenerationPin,
    ) -> InstanceResult<TaskHandle<InstanceResult<Instance>>> {
        let instance = build_instance(request, &target)?;
        let guards = (pin.clone(), self.lease(&instance.id)?);
        let service = self.clone();
        self.tasks
            .try_spawn_blocking(guards, move |cancel| {
                let record = service.publish(instance, &pin, Contents::New, None, &cancel)?;
                Ok(public_instance(record.instance))
            })
            .map_err(|_| InstanceError::Closed)
    }

    /// The caller's accepted task owns this work. Copying can take minutes, so
    /// it runs beside the async workers.
    pub(crate) async fn create_imported(
        &self,
        import: ImportedInstance,
        target: &CreateTarget,
        pin: GenerationPin,
        cancel: CancellationToken,
    ) -> InstanceResult<Instance> {
        let names = self
            .registry()
            .list()?
            .into_iter()
            .chain(self.registry().pending()?)
            .map(|record| record.instance.name)
            .collect::<Vec<_>>();
        let mut instance = build_instance(
            CreateInstanceRequest {
                name: super::duplicate::free_name(&import.name, &names),
                selection_id: target.selection_id.clone(),
                ..Default::default()
            },
            target,
        )?;
        instance.settings = import.settings;
        instance.last_played_at = import.last_played_at;
        let guards = (pin.clone(), self.lease(&instance.id)?);
        let service = self.clone();
        let work = self.tasks.try_spawn_blocking(guards, move |_| {
            let contents = Contents::Import(import.payload);
            let record = service.publish(instance, &pin, contents, None, &cancel)?;
            Ok(public_instance(record.instance))
        });
        let work = work.map_err(|_| InstanceError::Closed)?;
        work.join().await.unwrap_or(Err(InstanceError::Cancelled))
    }

    pub(crate) fn create_admitted(
        &self,
        request: CreateInstanceRequest,
        target: CreateTarget,
        pin: GenerationPin,
        setup: SetupIntent,
    ) -> InstanceResult<TaskHandle<InstanceResult<super::directory::RegisteredInstance>>> {
        let instance = build_instance(request, &target)?;
        let lease = self.lease(&instance.id)?;
        let service = self.clone();
        self.tasks
            .try_spawn_blocking((pin.clone(), lease.clone()), move |cancel| {
                let record =
                    service.publish(instance, &pin, Contents::New, Some(setup), &cancel)?;
                InstanceDirectories::admit_record(service.registry().clone(), record, pin, lease)
            })
            .map_err(|_| InstanceError::Closed)
    }

    pub fn update(
        &self,
        id: &InstanceId,
        patch: super::model::InstancePatch,
    ) -> InstanceResult<Instance> {
        let _admitted = self.directories.admit(id)?;
        let record = self.registry().update(id, patch)?;
        Ok(public_instance(record.instance))
    }

    /// Playing sessions may lend their existing admission for next-launch
    /// metadata. File mutations and deletion still require a fresh exclusion.
    /// Retain exact committed state for response projection before redaction.
    pub fn update_record_with_sessions(
        &self,
        id: &InstanceId,
        patch: super::model::InstancePatch,
        sessions: &crate::launch::session::SessionManager,
    ) -> InstanceResult<InstanceRecord> {
        match self.directories.admit(id) {
            Ok(_admitted) => self.registry().update(id, patch),
            Err(InstanceError::Busy) => {
                if self.tasks.is_closing() {
                    return Err(InstanceError::Closed);
                }
                let admitted = sessions.running_instance(id).ok_or(InstanceError::Busy)?;
                self.directories.update_retained(&admitted, patch)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn publish(
        &self,
        instance: Instance,
        pin: &GenerationPin,
        contents: Contents,
        setup: Option<SetupIntent>,
        cancel: &CancellationToken,
    ) -> InstanceResult<InstanceRecord> {
        check_cancel(cancel)?;
        let instances = instances_folder(pin)?;
        let record = self.registry().storage().transaction(|tx| {
            let library = pin.library_id().to_string();
            let registry = self.registry();
            let record = match &contents {
                Contents::Duplicate(source) => registry.reserve_duplicate(
                    tx,
                    source.record(),
                    instance.id,
                    Some(&instance.name),
                    &library,
                )?,
                Contents::New | Contents::Import(_) => registry.reserve(tx, instance, &library)?,
            };
            if let Some(setup) = &setup {
                if setup.request_json.len() > 4 * 1024 * 1024 {
                    return Err(InstanceError::InvalidInput);
                }
                tx.execute(
                    "INSERT INTO instance_setups(instance_id,plan_id,request_json,phase) VALUES(?1,?2,?3,'pending')",
                    params![record.instance.id.as_str(), setup.plan_id, setup.request_json],
                )?;
            }
            Ok(record)
        })?;
        let id = &record.instance.id;
        let unfinished = instances.join(format!("{UNFINISHED}{id}"));
        let named = fs::create_dir_all(&unfinished)
            .map_err(InstanceError::from)
            .and_then(|()| match contents {
                Contents::New => first_files(&unfinished, &record, setup.as_ref()),
                Contents::Duplicate(source) => {
                    super::duplicate::copy_game(source.folder(), &unfinished, cancel)?;
                    source.validate_current()
                }
                Contents::Import(payload) => {
                    payload.fill(&unfinished, cancel)?;
                    let trusted = open_folder(pin, &format!("{UNFINISHED}{id}"))
                        .and_then(|game| Ok(payload.trust_downloads(&game)?));
                    if let Err(error) = trusted {
                        tracing::warn!(?error, "The player may be asked about known mods");
                    }
                    Ok(())
                }
            })
            .and_then(|()| {
                for name in INITIAL_DIRECTORIES {
                    fs::create_dir_all(unfinished.join(name))?;
                }
                Ok(())
            })
            .and_then(|()| {
                check_cancel(cancel)?;
                flush(&unfinished)?;
                Ok(move_new(&unfinished, &instances.join(id.as_str()))?)
            });
        if let Err(error) = named {
            // The next start does what fails here.
            let _ = remove_tree(&unfinished);
            let _ = self.abandon(&record);
            return Err(error);
        }
        flush(&instances)
            .map_err(InstanceError::from)
            .and_then(|()| self.commit(&record))
            .map_err(|error| {
                tracing::error!(%error, "the next start finishes a new instance");
                InstanceError::SettlementRequired
            })
    }

    fn commit(&self, record: &InstanceRecord) -> InstanceResult<InstanceRecord> {
        let registry = self.registry();
        let committed = registry
            .storage()
            .transaction(|tx| registry.commit_reserved(tx, record))?;
        if let Some(telemetry) = &self.telemetry {
            telemetry.emit(TelemetryEvent::InstanceCreated {
                loader: TelemetryLoader::from_key(&committed.instance.loader_key),
            });
        }
        Ok(committed)
    }

    fn abandon(&self, record: &InstanceRecord) -> InstanceResult<()> {
        self.registry().storage().transaction(|tx| {
            self.registry().abandon_reserved(tx, record)?;
            tx.execute(
                "DELETE FROM instance_setups WHERE instance_id=?1",
                [record.instance.id.as_str()],
            )?;
            Ok(())
        })
    }
}

fn first_files(
    game: &Path,
    record: &InstanceRecord,
    setup: Option<&SetupIntent>,
) -> InstanceResult<()> {
    if let Some(setup) = setup {
        if let Some(archive) = &setup.archive {
            axial_fs::create(&game.join(super::from_pack::STORED_ARCHIVE), archive)?;
        }
        return Ok(());
    }
    let options = match record.instance.version_id.as_str() {
        "1.21.11-pre1" => "", // MC-304369: first-run preset crash
        // MC-307320: missing Vulkan surface extensions bypass the OpenGL fallback.
        #[cfg(windows)]
        "26.2-snapshot-1" => "preferredGraphicsBackend:\"opengl\"\n",
        _ => return Ok(()),
    };
    Ok(axial_fs::create(
        &game.join("options.txt"),
        options.as_bytes(),
    )?)
}

/// Runtime overrides may contain local paths or credentials. Keep them in the
/// registry, but retain the existing public redaction boundary.
pub fn public_instance(mut instance: Instance) -> Instance {
    if instance.java_selection.is_none() {
        use axial_minecraft::runtime::{RuntimeOverride, parse_runtime_override};
        instance.java_selection =
            Some(match parse_runtime_override(&instance.settings.java_path) {
                RuntimeOverride::None => JavaSelection::Inherited,
                RuntimeOverride::Component(component) => JavaSelection::Component {
                    component: component.as_str().to_string(),
                },
                RuntimeOverride::ExecutablePath(_) => JavaSelection::Custom,
            });
    }
    instance.settings.java_path.clear();
    instance.settings.extra_jvm_args.clear();
    instance
}

fn build_instance(
    request: CreateInstanceRequest,
    target: &CreateTarget,
) -> InstanceResult<Instance> {
    if request.selection_id.trim() != target.selection_id {
        return Err(InstanceError::Conflict);
    }
    let name = validate_name(&request.name)?;
    validate_label(&request.icon, 1024)?;
    let id = InstanceId::new();
    let preset = request.jvm_preset_id.unwrap_or_default();
    let settings = InstanceSettings {
        max_memory_mb: request.max_memory_mb.unwrap_or_default(),
        min_memory_mb: request.min_memory_mb.unwrap_or_default(),
        window_width: request.window_width.unwrap_or_default(),
        window_height: request.window_height.unwrap_or_default(),
        jvm_preset: if crate::settings::ConfigJvmPreset::parse(&preset).is_some() {
            preset
        } else {
            String::new()
        },
        auto_optimize: request.auto_optimize.unwrap_or(true),
        ..Default::default()
    };
    settings
        .validate()
        .map_err(|_| InstanceError::InvalidSettings)?;
    Ok(Instance {
        art_seed: request
            .art_seed
            .unwrap_or_else(|| super::directory::new_art_seed(&id)),
        id,
        name,
        version_id: target.version_id.clone(),
        created_at: crate::timestamp::now(),
        last_played_at: String::new(),
        settings,
        java_selection: None,
        icon: request.icon,
        loader_key: target.loader_key.clone(),
        minecraft_version: target.minecraft_version.clone(),
        revision: 1,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::duplicate::DuplicateRequest;
    use super::*;
    use crate::tasks::Exclusions;

    pub(crate) fn fixture() -> (tempfile::TempDir, InstanceService) {
        let fixture = crate::testing::Fixture::new();
        (
            fixture.root,
            InstanceService::new(fixture.directories, fixture.tasks),
        )
    }

    pub(crate) fn target() -> CreateTarget {
        CreateTarget {
            selection_id: "vanilla|1.21.4".into(),
            version_id: "1.21.4".into(),
            minecraft_version: "1.21.4".into(),
            loader_key: "vanilla".into(),
        }
    }

    pub(crate) fn request(name: &str) -> CreateInstanceRequest {
        CreateInstanceRequest {
            name: name.into(),
            selection_id: "vanilla|1.21.4".into(),
            ..Default::default()
        }
    }

    pub(crate) async fn create(service: &InstanceService, name: &str) -> Instance {
        service
            .create(
                request(name),
                target(),
                service.directories().library().admit().unwrap(),
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap()
    }

    pub(crate) fn payload_path(service: &InstanceService, id: &InstanceId) -> std::path::PathBuf {
        service
            .directories
            .library()
            .admit()
            .unwrap()
            .read_projection()
            .unwrap()
            .join("instances")
            .join(id.as_str())
    }

    #[tokio::test]
    async fn creation_publishes_verified_opaque_directory_and_rejects_duplicate_names() {
        let (_root, service) = fixture();
        let instance = create(&service, "Weekend / friends").await;
        let admitted = service.directories.admit(&instance.id).unwrap();
        admitted.validate_current().unwrap();
        assert_eq!(admitted.record().directory_name, instance.id.as_str());
        let path = payload_path(&service, &instance.id);
        assert!(path.join("mods").is_dir());
        assert!(!path.join("options.txt").exists());
        assert!(matches!(
            service
                .create(
                    request("Weekend / friends"),
                    target(),
                    service.directories().library().admit().unwrap()
                )
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(InstanceError::NameConflict)
        ));
        assert_eq!(service.registry().list().unwrap().len(), 1);
    }

    impl InstanceService {
        fn sessions_for_tests(&self) -> crate::launch::session::SessionManager {
            let storage = self.registry().shared_storage();
            crate::launch::session::SessionManager::new(self.tasks.clone(), storage).unwrap()
        }
    }

    #[tokio::test]
    async fn public_updates_preserve_java_selection_without_exposing_private_settings() {
        let (root, service) = fixture();
        let instance = create(&service, "Java selection").await;
        let custom = root.path().join("private-java-canary/bin/java");
        let args = "-Dprivate.arguments.canary=retained";
        let sessions = service.sessions_for_tests();
        let mut observations = Vec::new();
        for (java_path, selection) in [
            (
                custom.to_str().unwrap().to_string(),
                serde_json::json!({"kind": "custom"}),
            ),
            ("  ".to_string(), serde_json::json!({"kind": "inherited"})),
            (
                " jre-legacy ".to_string(),
                serde_json::json!({"kind": "component", "component": "jre-legacy"}),
            ),
        ] {
            let response = service
                .update(
                    &instance.id,
                    super::super::model::InstancePatch {
                        java_path: Some(java_path.clone()),
                        extra_jvm_args: Some(args.to_string()),
                        ..Default::default()
                    },
                )
                .unwrap();
            let initial_public = serde_json::to_value(&response).unwrap();
            let response = public_instance(
                service
                    .update_record_with_sessions(
                        &instance.id,
                        super::super::model::InstancePatch::default(),
                        &sessions,
                    )
                    .unwrap()
                    .instance,
            );
            let public = serde_json::to_value(&response).unwrap();
            let repeated = serde_json::to_value(public_instance(response)).unwrap();
            let retained = service.registry().get_live(&instance.id).unwrap();
            let persisted = serde_json::to_value(&retained.instance).unwrap();
            let raw = service
                .registry()
                .storage()
                .read(|db| -> InstanceResult<String> {
                    Ok(db.query_row(
                        "SELECT record_json FROM instances WHERE id=?1",
                        [instance.id.as_str()],
                        |row| row.get(0),
                    )?)
                })
                .unwrap();
            let stored: serde_json::Value = serde_json::from_str(&raw).unwrap();
            observations.push((
                initial_public,
                public,
                repeated,
                persisted,
                stored,
                java_path,
                selection,
            ));
        }
        let shutdown = service
            .tasks
            .shutdown(std::time::Duration::from_secs(1))
            .await;
        drop(service);
        if shutdown.is_err() {
            let _ = root.keep();
            panic!("Java selection fixture shutdown did not join");
        }
        drop(root);

        for (initial_public, public, repeated, persisted, stored, java_path, selection) in
            observations
        {
            assert!(stored["instance"].get("java_selection").is_none());
            assert_eq!(stored["instance"]["java_path"], java_path);
            assert_eq!(stored["instance"]["extra_jvm_args"], args);
            assert_eq!(persisted["java_path"], java_path);
            assert_eq!(persisted["extra_jvm_args"], args);
            assert!(persisted.get("java_selection").is_none());
            for projection in [initial_public, public, repeated] {
                assert_eq!(projection["java_path"], "");
                assert_eq!(projection["extra_jvm_args"], "");
                let encoded = projection.to_string();
                assert!(!encoded.contains("private-java-canary"));
                assert!(!encoded.contains("private.arguments.canary"));
                assert_eq!(projection["java_selection"], selection);
            }
        }
    }

    #[tokio::test]
    async fn creation_telemetry_is_consent_gated() {
        let (_root, service) = fixture();
        let telemetry = Telemetry::configured_for_test();
        let service = service.with_telemetry(telemetry.clone());
        create(&service, "Consent disabled").await;
        assert!(telemetry.queued_events_for_test().is_empty());
        telemetry
            .consent_change()
            .await
            .publish(true, Some("4d8fa83c-5815-4ea2-aac1-ddcc336c405e"));
        let instance = create(&service, "Private display label / not telemetry").await;
        assert_eq!(
            telemetry.queued_events_for_test(),
            [TelemetryEvent::InstanceCreated {
                loader: Some(TelemetryLoader::Vanilla)
            }]
        );
        assert!(
            service
                .create(
                    request(&instance.name),
                    target(),
                    service.directories().library().admit().unwrap()
                )
                .unwrap()
                .join()
                .await
                .unwrap()
                .is_err()
        );
        assert_eq!(telemetry.queued_events_for_test().len(), 1);
        service
            .duplicate(&instance.id, DuplicateRequest::default())
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            telemetry.queued_events_for_test(),
            [TelemetryEvent::InstanceCreated {
                loader: Some(TelemetryLoader::Vanilla)
            }; 2]
        );
    }

    #[tokio::test]
    async fn duplicate_copies_independent_user_bytes_and_leaves_logs_empty() {
        check_duplicate("1.21.11-pre1", Some("")).await;
        check_duplicate(
            "26.2-snapshot-1",
            cfg!(windows).then_some("preferredGraphicsBackend:\"opengl\"\n"),
        )
        .await;
    }

    async fn check_duplicate(version: &str, initial: Option<&str>) {
        let (_root, service) = fixture();
        let mut request = request("Source");
        request.selection_id = format!("vanilla|{version}");
        let target = CreateTarget {
            selection_id: request.selection_id.clone(),
            version_id: version.into(),
            minecraft_version: version.into(),
            ..target()
        };
        let admission = service.directories().library().admit().unwrap();
        let task = service.create(request, target, admission).unwrap();
        let source = task.join().await.unwrap().unwrap();
        let source_path = payload_path(&service, &source.id);
        let options = source_path.join("options.txt");
        assert_eq!(options.try_exists().unwrap(), initial.is_some());
        if let Some(initial) = initial {
            assert_eq!(std::fs::read_to_string(&options).unwrap(), initial);
        }
        std::fs::write(&options, b"music:0.5").unwrap();
        std::fs::write(source_path.join("mods/example.jar"), b"independent mod").unwrap();
        std::fs::create_dir(source_path.join("saves/World")).unwrap();
        std::fs::write(source_path.join("saves/World/level.dat"), b"valuable world").unwrap();
        std::fs::write(source_path.join("logs/latest.log"), b"old log").unwrap();
        std::fs::write(source_path.join("screenshots/old.png"), b"old picture").unwrap();
        let copied = service
            .duplicate(&source.id, DuplicateRequest::default())
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let copied_path = payload_path(&service, &copied.id);
        assert_eq!(copied.name, "Source copy");
        assert_eq!(
            std::fs::read(copied_path.join("saves/World/level.dat")).unwrap(),
            b"valuable world"
        );
        assert_eq!(
            std::fs::read(copied_path.join("mods/example.jar")).unwrap(),
            b"independent mod"
        );
        assert_eq!(
            std::fs::read(copied_path.join("screenshots/old.png")).unwrap(),
            b"old picture"
        );
        let logs = std::fs::read_dir(copied_path.join("logs")).unwrap();
        assert_eq!(logs.count(), 0);
        let copied_options = copied_path.join("options.txt");
        assert_eq!(std::fs::read(&copied_options).unwrap(), b"music:0.5");
        assert!(!copied_path.join("servers.dat").exists());
        std::fs::write(copied_options, b"music:0.0").unwrap();
        assert_eq!(std::fs::read(options).unwrap(), b"music:0.5");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_refused_duplicate_leaves_nothing_behind() {
        let (root, service) = fixture();
        let source = create(&service, "Source with link").await;
        let source_path = payload_path(&service, &source.id);
        std::os::unix::fs::symlink("/unrelated", source_path.join("config/link")).unwrap();
        let refused = service
            .duplicate(&source.id, DuplicateRequest::default())
            .unwrap()
            .join()
            .await
            .unwrap();
        assert!(matches!(refused, Err(InstanceError::NotCopyable(path)) if path == "config/link"));
        assert_eq!(service.registry().list().unwrap().len(), 1);
        assert!(service.registry().pending().unwrap().is_empty());
        assert_eq!(list(&root.path().join("instances")).unwrap().len(), 1);
        service
            .directories
            .admit(&source.id)
            .unwrap()
            .validate_current()
            .unwrap();
        assert!(
            std::fs::symlink_metadata(source_path.join("config/link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[tokio::test]
    async fn admitted_target_refuses_delete_and_update_until_lease_settles() {
        let (_root, service) = fixture();
        let instance = create(&service, "Running").await;
        let retained = service.directories.admit(&instance.id).unwrap();
        assert!(matches!(
            service.update(&instance.id, Default::default()),
            Err(InstanceError::Busy)
        ));
        let sessions = service.sessions_for_tests();
        assert!(matches!(
            service.update_record_with_sessions(&instance.id, Default::default(), &sessions),
            Err(InstanceError::Busy)
        ));
        assert!(service.delete(&instance.id, false).is_err());
        drop(retained);
        assert!(service.update(&instance.id, Default::default()).is_ok());
    }

    #[tokio::test]
    async fn retained_metadata_edit_uses_fresh_revision_and_keeps_file_exclusion_until_drop() {
        let (_root, service) = fixture();
        let instance = create(&service, "Playing").await;
        let captured = service.directories.admit(&instance.id).unwrap();
        captured
            .record_successful_launch("2026-09-27T10:00:00.000Z")
            .unwrap();
        let loan = captured.clone();
        drop(captured);
        service
            .directories
            .update_retained(
                &loan,
                super::super::model::InstancePatch {
                    name: Some("Renamed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let edited = service
            .directories
            .update_retained(
                &loan,
                super::super::model::InstancePatch {
                    max_memory_mb: Some(4096),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(edited.instance.name, "Renamed");
        assert_eq!(edited.instance.last_played_at, "2026-09-27T10:00:00.000Z");
        assert_eq!(edited.instance.settings.max_memory_mb, 4096);
        assert_eq!(public_instance(loan.record().instance.clone()), instance);
        assert!(matches!(
            loan.validate_current(),
            Err(InstanceError::Conflict)
        ));
        assert_eq!(service.registry().get_live(&instance.id).unwrap(), edited);
        assert!(matches!(
            service.directories.admit(&instance.id),
            Err(InstanceError::Busy)
        ));
        assert!(service.delete(&instance.id, false).is_err());
        drop(loan);
        assert!(service.directories.admit(&instance.id).is_ok());
    }

    #[tokio::test]
    async fn retained_metadata_edit_refuses_pending_effects_and_foreign_authority() {
        let (_root, service) = fixture();
        let instance = create(&service, "Playing").await;
        let loan = service.directories.admit(&instance.id).unwrap();
        let (_other_root, other) = fixture();
        assert!(matches!(
            other.directories.update_retained(&loan, Default::default()),
            Err(InstanceError::Conflict)
        ));
        let foreign_exclusions = InstanceDirectories::new(
            service.registry().clone(),
            service.directories.library().clone(),
            Exclusions::new(),
        );
        assert!(matches!(
            foreign_exclusions.update_retained(&loan, Default::default()),
            Err(InstanceError::Conflict)
        ));
        for (insert, remove) in [
            (
                "INSERT INTO content_batches VALUES(?1,'{}')",
                "DELETE FROM content_batches WHERE instance_id=?1",
            ),
            (
                "INSERT INTO instance_setups VALUES(?1,'pending','{}','pending')",
                "DELETE FROM instance_setups WHERE instance_id=?1",
            ),
        ] {
            service
                .registry()
                .storage()
                .transaction(|tx| -> InstanceResult<()> {
                    tx.execute(insert, [instance.id.as_str()])?;
                    Ok(())
                })
                .unwrap();
            assert!(matches!(
                service
                    .directories
                    .update_retained(&loan, Default::default()),
                Err(InstanceError::Busy)
            ));
            assert_eq!(
                service.registry().get_live(&instance.id).unwrap(),
                *loan.record()
            );
            service
                .registry()
                .storage()
                .transaction(|tx| -> InstanceResult<()> {
                    tx.execute(remove, [instance.id.as_str()])?;
                    Ok(())
                })
                .unwrap();
        }
        assert!(
            service
                .directories
                .update_retained(&loan, Default::default())
                .is_ok()
        );
    }

    #[tokio::test]
    async fn retained_metadata_edit_refuses_a_replaced_folder() {
        let (root, service) = fixture();
        let instance = create(&service, "Playing").await;
        let loan = service.directories.admit(&instance.id).unwrap();
        let before = service.registry().get_live(&instance.id).unwrap();
        let game = payload_path(&service, &instance.id);
        std::fs::write(game.join("options.txt"), b"original").unwrap();
        let preserved = root.path().join("preserved");
        std::fs::rename(&game, &preserved).unwrap();
        std::fs::create_dir(&game).unwrap();
        std::fs::write(game.join("options.txt"), b"replacement").unwrap();
        assert!(
            service
                .directories
                .update_retained(
                    &loan,
                    super::super::model::InstancePatch {
                        name: Some("Must not be stored".into()),
                        ..Default::default()
                    }
                )
                .is_err()
        );
        assert_eq!(service.registry().get_live(&instance.id).unwrap(), before);
        assert_eq!(
            std::fs::read(preserved.join("options.txt")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(game.join("options.txt")).unwrap(),
            b"replacement"
        );
    }

    #[tokio::test]
    async fn setup_intent_fences_the_live_instance_after_its_creator_releases_admission() {
        let (_root, service) = fixture();
        let setup = SetupIntent {
            plan_id: uuid::Uuid::new_v4().to_string(),
            request_json: "{}".into(),
            archive: None,
        };
        let admitted = service
            .create_admitted(
                request("Content pending"),
                target(),
                service.directories().library().admit().unwrap(),
                setup,
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let id = admitted.record().instance.id.clone();
        assert!(service.registry().get_live(&id).is_ok());
        drop(admitted);
        assert!(matches!(
            service.directories.admit(&id),
            Err(InstanceError::Busy)
        ));
        let settlement = service.directories.admit_for_setup_settlement(&id).unwrap();
        settlement.validate_current().unwrap();
    }

    #[tokio::test]
    async fn cancellation_before_effects_does_not_reserve_or_publish_an_instance() {
        let (_root, service) = fixture();
        let instance = build_instance(request("Cancelled"), &target()).unwrap();
        let pin = service.directories.library().admit().unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            service.publish(instance, &pin, Contents::New, None, &cancel),
            Err(InstanceError::Cancelled)
        ));
        assert!(service.registry().list().unwrap().is_empty());
        assert!(service.registry().pending().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_start_finishes_or_undoes_what_an_exit_cut() {
        let (root, service) = fixture();
        let instances = root.path().join("instances");
        let [stays, returns, forgotten] = ["Stays", "Returns", "Forgotten"];
        let stays = create(&service, stays).await.id;
        let returns = create(&service, returns).await.id;
        let forgotten = create(&service, forgotten).await.id;
        fs::write(
            instances.join(returns.as_str()).join("options.txt"),
            b"mine",
        )
        .unwrap();
        let leaving = |id: &InstanceId| instances.join(format!("{REMOVED}{id}"));
        fs::rename(instances.join(returns.as_str()), leaving(&returns)).unwrap();
        service
            .delete(&forgotten, true)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        fs::rename(instances.join(forgotten.as_str()), leaving(&forgotten)).unwrap();

        let registry = service.registry();
        let mut reserved = |name: &str| {
            let instance = build_instance(request(name), &target()).unwrap();
            let library = service.directories.library().admit().unwrap().library_id();
            let library = library.to_string();
            let reserved = registry
                .storage()
                .transaction(|tx| registry.reserve(tx, instance, &library));
            reserved.unwrap().instance.id
        };
        let [named, unfinished, empty] = ["Named", "Unfinished", "Empty"].map(&mut reserved);
        fs::create_dir(instances.join(named.as_str())).unwrap();
        for id in [&unfinished, &InstanceId::new()] {
            fs::create_dir_all(instances.join(format!("{UNFINISHED}{id}/saves/World"))).unwrap();
        }

        for _ in 0..2 {
            service.recover().unwrap();
            let live = registry.list().unwrap();
            let live = live.iter().map(|record| record.instance.id.clone());
            assert_eq!(
                live.collect::<Vec<_>>(),
                [stays.clone(), returns.clone(), named.clone()]
            );
            assert!(registry.pending().unwrap().is_empty());
            assert!(matches!(
                registry.get_record(&empty),
                Err(InstanceError::NotFound)
            ));
            assert_eq!(list(&instances).unwrap().len(), 3);
            let options = instances.join(returns.as_str()).join("options.txt");
            assert_eq!(fs::read(options).unwrap(), b"mine");
        }
        // A program that holds something open at the start delays it to the next use.
        fs::rename(instances.join(returns.as_str()), leaving(&returns)).unwrap();
        drop(service.directories.admit(&returns).unwrap());
        assert!(!leaving(&returns).exists());
    }
}
