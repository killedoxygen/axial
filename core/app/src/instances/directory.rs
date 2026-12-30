//! The registry owns instance rows; other features compose its commands inside
//! their own metadata transaction instead of writing the table directly.

use super::model::{
    Instance, InstanceError, InstanceId, InstancePatch, InstanceRecord, InstanceResult,
    validate_name,
};
use crate::storage::{
    MetadataStore, Migration,
    rusqlite::{self, OptionalExtension, Transaction, params},
};
use crate::{
    files::{PortableName, ScopedDirectory},
    library::{GenerationPin, LibraryLifecycle},
    tasks::{ExclusionLease, Exclusions},
};
use axial_fs::{FileTrouble, REMOVED, UNFINISHED};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Sole issuer of registered instance file authority. Mutations reserve the
/// opaque target; reads retain and recheck its exact binding.
#[derive(Clone)]
pub struct InstanceDirectories {
    registry: Registry,
    library: LibraryLifecycle,
    exclusions: Exclusions,
}

impl InstanceDirectories {
    pub fn new(registry: Registry, library: LibraryLifecycle, exclusions: Exclusions) -> Self {
        Self {
            registry,
            library,
            exclusions,
        }
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }
    pub fn library(&self) -> &LibraryLifecycle {
        &self.library
    }
    pub fn exclusions(&self) -> &Exclusions {
        &self.exclusions
    }

    pub fn admit(&self, id: &InstanceId) -> InstanceResult<RegisteredInstance> {
        self.admit_checked(id, true, true)
    }

    /// The same for the queue, which took the instance when its turn came.
    pub(crate) fn admit_taken(
        &self,
        id: &InstanceId,
        pin: GenerationPin,
        exclusion: ExclusionLease,
    ) -> InstanceResult<RegisteredInstance> {
        if !exclusion.has_target(id.as_str()) {
            return Err(InstanceError::Busy);
        }
        self.admit_settled(id, pin, exclusion, true, true)
    }

    /// Where the folders of all instances lie, also those that a removal kept.
    pub(crate) fn parent(&self) -> InstanceResult<PathBuf> {
        let pin = self
            .library
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        instances_folder(&pin)
    }

    pub(crate) fn admit_read(&self, id: &InstanceId) -> InstanceResult<ReadInstance> {
        self.open_read(id, false)
    }

    /// What a page shows. A change of the content or the setup can be running meanwhile.
    pub(crate) fn admit_view(&self, id: &InstanceId) -> InstanceResult<ReadInstance> {
        self.open_read(id, true)
    }

    fn open_read(&self, id: &InstanceId, beside_changes: bool) -> InstanceResult<ReadInstance> {
        let pin = self
            .library
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        let record = self.registry.get_live(id)?;
        let admitted = ReadInstance {
            registry: self.registry.clone(),
            directory: open_registered_directory(&record, &pin)?,
            folder: instances_folder(&pin)?.join(record.instance.id.as_str()),
            record,
            beside_changes,
        };
        admitted.validate_current()?;
        Ok(admitted)
    }

    /// The session lends its existing exclusion for metadata only. Startup
    /// recency and earlier edits may have advanced the row since launch.
    pub(super) fn update_retained(
        &self,
        admitted: &RegisteredInstance,
        patch: InstancePatch,
    ) -> InstanceResult<InstanceRecord> {
        if !Arc::ptr_eq(&self.registry.storage, &admitted.registry.storage)
            || !admitted.exclusion.belongs_to(&self.exclusions)
        {
            return Err(InstanceError::Conflict);
        }
        let current = validate_live_binding(&self.registry, &admitted.record, &admitted.directory)?;
        self.registry.update(&current.instance.id, patch)
    }

    /// A game shares the library with other games, but its instance with nobody.
    pub(crate) fn admit_to_play(&self, id: &InstanceId) -> InstanceResult<RegisteredInstance> {
        let pin = self
            .library
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        let library = crate::install::queue::library_artifact(&pin.library_id().to_string());
        let exclusion = self
            .exclusions
            .try_acquire_read_artifacts([id.as_str()], [library])
            .map_err(|_| InstanceError::Busy)?;
        let record = self.registry.get_live(id)?;
        Self::admit_record(self.registry.clone(), record, pin, exclusion)
    }

    pub(crate) fn admit_content_settlement(
        &self,
        id: &InstanceId,
    ) -> InstanceResult<RegisteredInstance> {
        self.admit_checked(id, false, false)
    }

    pub(crate) fn admit_for_setup_settlement(
        &self,
        id: &InstanceId,
    ) -> InstanceResult<RegisteredInstance> {
        self.admit_checked(id, true, false)
    }

    fn admit_checked(
        &self,
        id: &InstanceId,
        check_content: bool,
        check_setup: bool,
    ) -> InstanceResult<RegisteredInstance> {
        let pin = self
            .library
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        let exclusion = self
            .exclusions
            .try_acquire([id.as_str()], [])
            .map_err(|_| InstanceError::Busy)?;
        self.admit_settled(id, pin, exclusion, check_content, check_setup)
    }

    fn admit_settled(
        &self,
        id: &InstanceId,
        pin: GenerationPin,
        exclusion: ExclusionLease,
        check_content: bool,
        check_setup: bool,
    ) -> InstanceResult<RegisteredInstance> {
        if check_content && crate::content::install::has_pending(self.registry.storage(), id)? {
            return Err(InstanceError::Busy);
        }
        if check_setup && super::setup::has_pending(self.registry.storage(), id)? {
            return Err(InstanceError::Busy);
        }
        let record = self.registry.get_live(id)?;
        Self::admit_record(self.registry.clone(), record, pin, exclusion)
    }

    pub(crate) fn admit_record(
        registry: Registry,
        record: InstanceRecord,
        pin: GenerationPin,
        exclusion: ExclusionLease,
    ) -> InstanceResult<RegisteredInstance> {
        let instances = instances_folder(&pin)?;
        into_place(&instances, &record.instance.id)?;
        Ok(RegisteredInstance {
            registry,
            directory: open_registered_directory(&record, &pin)?,
            folder: instances.join(record.instance.id.as_str()),
            record,
            pin,
            exclusion,
        })
    }
}

fn open_registered_directory(
    record: &InstanceRecord,
    pin: &GenerationPin,
) -> InstanceResult<ScopedDirectory> {
    open_folder(pin, record.instance.id.as_str())
}

/// One of the folders beside each other in `instances`.
pub(super) fn open_folder(pin: &GenerationPin, name: &str) -> InstanceResult<ScopedDirectory> {
    let name = PortableName::new_exact(name).map_err(|_| FileTrouble::Unknown)?;
    Ok(instances_parent(pin)?.open_directory(&name)?)
}

/// Bounded resource reads retain the directory's generation pin, not a mutation
/// lease. Recheck the live binding before returning owned bytes or metadata.
pub(crate) struct ReadInstance {
    registry: Registry,
    record: InstanceRecord,
    directory: ScopedDirectory,
    folder: PathBuf,
    beside_changes: bool,
}

impl ReadInstance {
    pub(crate) fn record(&self) -> &InstanceRecord {
        &self.record
    }

    pub(crate) fn game_directory(&self) -> &ScopedDirectory {
        &self.directory
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    pub(crate) fn validate_current(&self) -> InstanceResult<InstanceRecord> {
        if self.beside_changes {
            return validate_binding(&self.registry, &self.record, &self.directory);
        }
        validate_live_binding(&self.registry, &self.record, &self.directory)
    }
}

fn validate_live_binding(
    registry: &Registry,
    captured: &InstanceRecord,
    directory: &ScopedDirectory,
) -> InstanceResult<InstanceRecord> {
    let current = validate_binding(registry, captured, directory)?;
    let id = &captured.instance.id;
    if crate::content::install::has_pending(registry.storage(), id)?
        || super::setup::has_pending(registry.storage(), id)?
    {
        return Err(InstanceError::Busy);
    }
    Ok(current)
}

fn validate_binding(
    registry: &Registry,
    captured: &InstanceRecord,
    directory: &ScopedDirectory,
) -> InstanceResult<InstanceRecord> {
    directory
        .pin()
        .revalidate()
        .map_err(|_| InstanceError::LibraryUnavailable)?;
    directory.revalidate()?;
    let id = &captured.instance.id;
    let current = registry.get_live(id)?;
    if current.instance.version_id != captured.instance.version_id
        || current.instance.loader_key != captured.instance.loader_key
        || current.instance.minecraft_version != captured.instance.minecraft_version
    {
        return Err(InstanceError::Conflict);
    }
    Ok(current)
}

/// The revision of a record that nothing has changed since its instance was made.
pub(super) const CREATED_REVISION: u64 = 1;

/// Retain this value through all work, including process output drainage and
/// persistence. A clone transfers the same admission, not a new operation.
#[derive(Clone)]
pub struct RegisteredInstance {
    registry: Registry,
    record: InstanceRecord,
    directory: ScopedDirectory,
    folder: PathBuf,
    pin: GenerationPin,
    exclusion: ExclusionLease,
}

impl RegisteredInstance {
    pub fn record(&self) -> &InstanceRecord {
        &self.record
    }
    pub(crate) fn game_directory(&self) -> &ScopedDirectory {
        &self.directory
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }
    pub fn generation(&self) -> &GenerationPin {
        &self.pin
    }
    pub fn exclusion(&self) -> &ExclusionLease {
        &self.exclusion
    }
    pub fn lease(&self) -> &ExclusionLease {
        &self.exclusion
    }

    pub fn validate_current(&self) -> InstanceResult<()> {
        self.pin
            .revalidate()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        self.directory.revalidate()?;
        let current = self.registry.get_live(&self.record.instance.id)?;
        if current != self.record {
            return Err(InstanceError::Conflict);
        }
        Ok(())
    }

    pub fn revalidate(&self) -> InstanceResult<()> {
        self.validate_current()
    }

    /// The same admission, with the record as it is now.
    pub(crate) fn with_current_record(self) -> InstanceResult<Self> {
        let record = self.registry.get_live(&self.record.instance.id)?;
        Ok(Self { record, ..self })
    }

    /// The session calls this only after observing successful startup, while
    /// retaining the same admission that was validated before process spawn.
    pub(crate) fn record_successful_launch(&self, launched_at: &str) -> InstanceResult<()> {
        self.validate_current()?;
        self.registry
            .record_successful_launch(&self.record, launched_at)
    }
}

/// The folder of an instance with a record gets its name, if an exit came before that or
/// stopped its removal. The start can't do it while a program holds something open in it.
pub(super) fn into_place(instances: &Path, id: &InstanceId) -> std::io::Result<()> {
    let game = instances.join(id.as_str());
    if game.exists() {
        return Ok(());
    }
    let elsewhere = [UNFINISHED, REMOVED].map(|name| instances.join(format!("{name}{id}")));
    match elsewhere.iter().find(|folder| folder.exists()) {
        Some(folder) => axial_fs::move_new(folder, &game),
        None => Ok(()),
    }
}

pub(crate) fn instances_folder(pin: &GenerationPin) -> InstanceResult<PathBuf> {
    let root = pin.read_projection();
    let root = root.map_err(|_| InstanceError::LibraryUnavailable)?;
    Ok(root.join("instances"))
}

fn instances_parent(pin: &GenerationPin) -> InstanceResult<ScopedDirectory> {
    let root = pin.files().map_err(|_| InstanceError::LibraryUnavailable)?;
    Ok(root.open_directory(&PortableName::new_exact("instances").expect("fixed portable name"))?)
}

pub const MIGRATION: Migration = Migration {
    id: "instances.v1",
    sql: "CREATE TABLE instances (
        id TEXT PRIMARY KEY NOT NULL,
        name TEXT NOT NULL UNIQUE,
        record_json TEXT NOT NULL
    );
    CREATE TABLE instance_selection (
        singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
        instance_id TEXT
    );
    INSERT INTO instance_selection(singleton, instance_id) VALUES(1, NULL);",
};

#[derive(Clone)]
pub struct Registry {
    storage: Arc<MetadataStore>,
}

impl Registry {
    /// Migrations are run once by the composition owner before construction.
    pub fn new(storage: Arc<MetadataStore>) -> Self {
        Self { storage }
    }

    pub fn storage(&self) -> &MetadataStore {
        &self.storage
    }

    pub(crate) fn shared_storage(&self) -> Arc<MetadataStore> {
        self.storage.clone()
    }

    pub fn list(&self) -> InstanceResult<Vec<InstanceRecord>> {
        self.storage.read(|connection| {
            let mut statement =
                connection.prepare("SELECT record_json FROM instances ORDER BY rowid")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .map(|row| decode(&row?))
                .collect()
        })
    }

    /// The tones that the next instances get, as they would come one after the other.
    pub(crate) fn tones(&self) -> InstanceResult<Vec<u8>> {
        self.storage.read(tones)
    }

    /// Removes the records that can't be read. Their folders are still there.
    pub(crate) fn keep_readable(&self, tx: &Transaction<'_>) -> InstanceResult<()> {
        let mut statement = tx.prepare("SELECT id, record_json FROM instances")?;
        let records = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, String)>, _>>()?;
        for (id, _) in records.iter().filter(|(_, json)| decode(json).is_err()) {
            tx.execute("DELETE FROM instances WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn get_live(&self, id: &InstanceId) -> InstanceResult<InstanceRecord> {
        self.storage.read(|connection| get_in(connection, id))
    }

    pub fn last_instance_id(&self) -> InstanceResult<Option<InstanceId>> {
        self.storage.read(|connection| {
            let raw: Option<String> = connection.query_row(
                "SELECT instance_id FROM instance_selection WHERE singleton = 1",
                [],
                |row| row.get(0),
            )?;
            raw.map(|id| id.parse()).transpose()
        })
    }

    #[cfg(test)]
    pub(crate) fn select(&self, id: &InstanceId) -> InstanceResult<()> {
        self.storage.transaction(|tx| {
            get_in(tx, id)?;
            tx.execute(
                "UPDATE instance_selection SET instance_id = ?1 WHERE singleton = 1",
                [id.as_str()],
            )?;
            Ok(())
        })
    }

    fn record_successful_launch(
        &self,
        expected: &InstanceRecord,
        launched_at: &str,
    ) -> InstanceResult<()> {
        self.storage.transaction(|tx| {
            let mut record = get_in(tx, &expected.instance.id)?;
            require_exact(&record, expected)?;
            record.instance.last_played_at = launched_at.to_owned();
            advance(&mut record)?;
            write(tx, &record)?;
            let selected = tx.execute(
                "UPDATE instance_selection SET instance_id = ?1 WHERE singleton = 1",
                [record.instance.id.as_str()],
            )?;
            if selected != 1 {
                return Err(InstanceError::Conflict);
            }
            Ok(())
        })
    }

    /// Call only inside an admitted operation holding this instance's exclusion.
    pub fn update(&self, id: &InstanceId, patch: InstancePatch) -> InstanceResult<InstanceRecord> {
        self.storage.transaction(|tx| {
            let mut record = get_in(tx, id)?;
            patch.apply(&mut record.instance)?;
            if name_taken(tx, &record.instance.name, Some(id))? {
                return Err(InstanceError::NameConflict);
            }
            advance(&mut record)?;
            write(tx, &record)?;
            Ok(record)
        })
    }

    /// Knows the instance from now on. Its files are all on the disk already.
    pub fn insert(
        &self,
        tx: &Transaction<'_>,
        mut instance: Instance,
    ) -> InstanceResult<InstanceRecord> {
        instance.java_selection = None;
        instance.name = validate_name(&instance.name)?;
        instance
            .settings
            .validate()
            .map_err(|_| InstanceError::InvalidSettings)?;
        if name_taken(tx, &instance.name, None)? {
            return Err(InstanceError::NameConflict);
        }
        if instance.tone.is_none() {
            instance.tone = tones(tx)?.first().copied();
        }
        instance.revision = CREATED_REVISION;
        let record = InstanceRecord { instance };
        tx.execute(
            "INSERT INTO instances(id,name,record_json) VALUES(?1,?2,?3)",
            record_params(&record)?,
        )?;
        Ok(record)
    }

    /// `name`, or the first of `name 2`, `name 3`, ... that no instance has.
    pub(crate) fn free_name(&self, tx: &Transaction<'_>, name: &str) -> InstanceResult<String> {
        let mut names = tx.prepare("SELECT name FROM instances")?;
        let names = names
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(super::duplicate::free_name(name, &names))
    }

    pub fn remove(&self, tx: &Transaction<'_>, expected: &InstanceRecord) -> InstanceResult<()> {
        let record = get_in(tx, &expected.instance.id)?;
        require_exact(&record, expected)?;
        tx.execute(
            "DELETE FROM instances WHERE id = ?1",
            [record.instance.id.as_str()],
        )?;
        tx.execute(
            "UPDATE instance_selection SET instance_id = NULL WHERE instance_id = ?1",
            [record.instance.id.as_str()],
        )?;
        Ok(())
    }
}

pub(crate) fn get_in(
    connection: &rusqlite::Connection,
    id: &InstanceId,
) -> InstanceResult<InstanceRecord> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT record_json FROM instances WHERE id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let record = decode(&raw.ok_or(InstanceError::NotFound)?)?;
    if record.instance.id != *id {
        return Err(InstanceError::InvalidInput);
    }
    Ok(record)
}

pub(super) fn decode(raw: &str) -> InstanceResult<InstanceRecord> {
    let instance: Instance = serde_json::from_str(raw).map_err(|_| InstanceError::InvalidInput)?;
    validate_name(&instance.name)?;
    instance
        .settings
        .validate()
        .map_err(|_| InstanceError::InvalidSettings)?;
    Ok(InstanceRecord { instance })
}

fn name_taken(
    connection: &rusqlite::Connection,
    name: &str,
    except: Option<&InstanceId>,
) -> InstanceResult<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM instances WHERE name = ?1 AND (?2 IS NULL OR id != ?2))",
        params![name, except.map(InstanceId::as_str)],
        |row| row.get(0),
    )?)
}

fn record_params(record: &InstanceRecord) -> InstanceResult<[String; 3]> {
    let mut stored = record.instance.clone();
    stored.java_selection = None;
    let json = serde_json::to_string(&stored).map_err(|_| InstanceError::InvalidInput)?;
    Ok([stored.id.as_str().to_owned(), stored.name, json])
}

pub(super) fn write(tx: &Transaction<'_>, record: &InstanceRecord) -> InstanceResult<()> {
    let affected = tx.execute(
        "UPDATE instances SET name=?2,record_json=?3 WHERE id=?1",
        record_params(record)?,
    )?;
    if affected != 1 {
        return Err(InstanceError::NotFound);
    }
    Ok(())
}

fn require_exact(record: &InstanceRecord, expected: &InstanceRecord) -> InstanceResult<()> {
    if record != expected {
        return Err(InstanceError::Conflict);
    }
    Ok(())
}

pub(super) fn advance(record: &mut InstanceRecord) -> InstanceResult<()> {
    let revision = record.instance.revision.checked_add(1);
    record.instance.revision = revision.ok_or(InstanceError::Conflict)?;
    Ok(())
}

fn tones(connection: &rusqlite::Connection) -> InstanceResult<Vec<u8>> {
    let mut used = connection.prepare("SELECT record_json ->> 'tone' FROM instances")?;
    let used = used
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<Option<u8>>, _>>()?;
    Ok(super::tone::upcoming(used.into_iter().flatten()))
}

pub(crate) fn new_art_seed(id: &InstanceId) -> u32 {
    let uuid = uuid::Uuid::parse_str(id.as_str()).expect("validated instance identity");
    u32::from_le_bytes(uuid.as_bytes()[..4].try_into().expect("four bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::InstanceSettings;

    fn instance(name: &str) -> Instance {
        Instance {
            id: InstanceId::new(),
            name: name.to_owned(),
            version_id: "1.21.1".to_owned(),
            created_at: "2026-09-08T09:00:00Z".to_owned(),
            last_played_at: String::new(),
            art_seed: 42,
            tone: None,
            settings: InstanceSettings::default(),
            java_selection: None,
            icon: String::new(),
            loader_key: "vanilla".to_owned(),
            minecraft_version: "1.21.1".to_owned(),
            revision: 0,
        }
    }

    fn memory() -> Registry {
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        Registry::new(storage)
    }

    fn publish(registry: &Registry, name: &str) -> InstanceRecord {
        registry
            .storage()
            .transaction(|tx| registry.insert(tx, instance(name)))
            .unwrap()
    }

    #[test]
    fn registry_encoding_excludes_derived_java_selection() {
        use super::super::model::JavaSelection;

        let registry = memory();
        let mut input = instance("Presentation is not authority");
        input.java_selection = Some(JavaSelection::Custom);
        let private = registry
            .storage()
            .transaction(|tx| registry.insert(tx, input))
            .unwrap();
        assert!(private.instance.java_selection.is_none());

        let mut projected = private.clone();
        projected.instance.java_selection = Some(JavaSelection::Component {
            component: "jre-legacy".to_string(),
        });
        let [_, _, raw] = record_params(&projected).unwrap();
        let stored: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(stored.get("java_selection").is_none());
        assert_eq!(stored, serde_json::to_value(private.instance).unwrap());
    }

    #[test]
    fn restart_preserves_identity_settings_and_selection() {
        let temp = tempfile::Builder::new()
            .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
            .unwrap();
        let path = temp.path().join("metadata.sqlite3");
        let expected = {
            let storage = Arc::new(MetadataStore::open(&path).unwrap());
            storage.migrate(&[MIGRATION]).unwrap();
            let registry = Registry::new(storage);
            let created = publish(&registry, "Weekend / friends");
            registry.select(&created.instance.id).unwrap();
            registry
                .update(
                    &created.instance.id,
                    InstancePatch {
                        name: Some("Renamed / display label".to_owned()),
                        max_memory_mb: Some(4096),
                        window_width: Some(1280),
                        ..InstancePatch::default()
                    },
                )
                .unwrap()
        };
        let storage = Arc::new(MetadataStore::open(&path).unwrap());
        storage.migrate(&[MIGRATION]).unwrap();
        let registry = Registry::new(storage);
        assert_eq!(registry.list().unwrap(), vec![expected.clone()]);
        assert_eq!(
            registry.last_instance_id().unwrap(),
            Some(expected.instance.id.clone())
        );
    }

    #[test]
    fn launch_recency_rolls_back_both_fields_when_selection_write_fails() {
        let registry = memory();
        let previous = publish(&registry, "Previous");
        registry
            .record_successful_launch(&previous, "2026-09-26T10:00:00.000Z")
            .unwrap();
        let current = publish(&registry, "Current");
        registry
            .storage()
            .transaction(|tx| -> InstanceResult<()> {
                tx.execute_batch(
                    "CREATE TRIGGER reject_launch_selection BEFORE UPDATE ON instance_selection
                     BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            registry
                .record_successful_launch(&current, "2026-09-27T10:00:00.000Z")
                .is_err()
        );
        assert_eq!(registry.get_live(&current.instance.id).unwrap(), current);
        assert_eq!(
            registry.last_instance_id().unwrap(),
            Some(previous.instance.id)
        );
    }

    #[test]
    fn stale_launch_cannot_overwrite_instance_settings_or_selection() {
        let registry = memory();
        let captured = publish(&registry, "Current");
        let edited = registry
            .update(
                &captured.instance.id,
                InstancePatch {
                    max_memory_mb: Some(4096),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(matches!(
            registry.record_successful_launch(&captured, "2026-09-27T10:00:00.000Z"),
            Err(InstanceError::Conflict)
        ));
        assert_eq!(registry.get_live(&captured.instance.id).unwrap(), edited);
        assert!(registry.last_instance_id().unwrap().is_none());
    }

    #[test]
    fn a_removal_takes_its_transaction_along_and_needs_the_newest_record() {
        let registry = memory();
        let current = publish(&registry, "Survival");
        let remove = |record: &InstanceRecord, end: InstanceResult<()>| {
            let storage = registry.storage();
            storage.transaction(|tx| registry.remove(tx, record).and(end))
        };
        assert!(remove(&current, Err(InstanceError::Closed)).is_err());
        assert_eq!(registry.get_live(&current.instance.id).unwrap(), current);
        let changed = registry.update(&current.instance.id, InstancePatch::default());
        assert!(matches!(
            remove(&current, Ok(())),
            Err(InstanceError::Conflict)
        ));
        remove(&changed.unwrap(), Ok(())).unwrap();
        assert!(registry.list().unwrap().is_empty());
    }
}
