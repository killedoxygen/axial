//! Opens the profile's records, also when they are damaged. The damaged file is
//! put aside and what can still be read of it goes into a new one. Instances
//! whose record is lost come back from their folders.
//!
//! An empty database is the only sign that there is something to bring back, and
//! one transaction fills it. So a start that was interrupted begins again.

use crate::{
    accounts::{directory::AccountDirectory, model::AccountError},
    instances::{
        directory::Registry,
        found::{Adopted, Folders},
        model::InstanceError,
    },
    library::{ApplicationRootPin, LibraryLifecycle},
    profile::Profile,
    settings::{SettingsError, SettingsStore},
    storage::{
        MetadataStore, SCHEMA, StorageError,
        rusqlite::{self, Connection, ErrorCode, OpenFlags, Transaction, types::Value},
    },
};
use axial_fs::{FileTrouble, LeafName, Outcome, Resolution};
use std::{path::Path, sync::Arc};

const FILE: &str = "metadata.sqlite";
/// Followed by the moment, so the last name is the newest.
const DAMAGED: &str = "metadata.damaged-";
const MAX_ENTRIES: usize = 4096;

pub struct Records {
    pub metadata: Arc<MetadataStore>,
    pub settings: Arc<SettingsStore>,
    pub accounts: Arc<AccountDirectory>,
    /// What the player has to know about lost records.
    pub warnings: Vec<String>,
}

enum Failure {
    Damaged,
    Storage(StorageError),
    Other(String),
}

impl From<StorageError> for Failure {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Corrupt => Self::Damaged,
            error => Self::Storage(error),
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        StorageError::from(error).into()
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Other(FileTrouble::from(error).to_string())
    }
}

impl From<SettingsError> for Failure {
    fn from(error: SettingsError) -> Self {
        match error {
            SettingsError::Corrupt => Self::Damaged,
            SettingsError::Storage(error) => error.into(),
            error => Self::Other(error.to_string()),
        }
    }
}

impl From<AccountError> for Failure {
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::InvalidStoredData => Self::Damaged,
            error => Self::Other(error.to_string()),
        }
    }
}

impl From<InstanceError> for Failure {
    fn from(error: InstanceError) -> Self {
        match error {
            InstanceError::Storage(error) => error.into(),
            InstanceError::InvalidInput
            | InstanceError::InvalidName
            | InstanceError::InvalidSettings => Self::Damaged,
            error => Self::Other(error.to_string()),
        }
    }
}

pub fn open(
    profile: &Profile,
    library: &LibraryLifecycle,
    telemetry_exported: bool,
) -> Result<Records, String> {
    let root = library
        .admit_application_root()
        .map_err(|error| error.to_string())?;
    let open = || attempt(profile.root(), &root, library, telemetry_exported);
    let result = open().or_else(|failure| match failure {
        Failure::Damaged => put_aside(&root).and_then(|()| open()),
        failure => Err(failure),
    });
    result.map_err(|failure| match failure {
        Failure::Damaged => {
            "Axial's records are damaged, and Axial couldn't make new ones. Your files are untouched."
                .into()
        }
        Failure::Storage(StorageError::Busy) => {
            "Another program is using Axial's records. Close it and try again.".into()
        }
        Failure::Storage(StorageError::BudgetExceeded) => {
            "Reading Axial's records took too long. Try again when the disk is less busy.".into()
        }
        Failure::Storage(StorageError::WrongApplication) => {
            "The selected folder contains the records of a different application.".into()
        }
        Failure::Storage(StorageError::InvalidMigration(_)) => format!(
            "This profile was made by another version of Axial and cannot be opened.\n\nTo start fresh, close Axial, move this folder somewhere else and open Axial again:\n{}",
            profile.root().display(),
        ),
        Failure::Storage(error) => error.trouble().to_string(),
        Failure::Other(message) => message,
    })
}

fn attempt(
    path: &Path,
    root: &ApplicationRootPin,
    library: &LibraryLifecycle,
    telemetry_exported: bool,
) -> Result<Records, Failure> {
    let metadata = Arc::new(MetadataStore::open(path.join(FILE))?);
    let registry = Registry::new(metadata.clone());
    let warnings = if metadata.is_new()? {
        let damaged = damaged(root)?.map(|name| path.join(name));
        let folders = Folders::look(library)?;
        let adopted = metadata.transaction(|tx| -> Result<_, Failure> {
            MetadataStore::migrate_in(tx, SCHEMA)?;
            if let Some(damaged) = &damaged {
                salvage(damaged, tx)?;
                crate::settings::keep_readable(tx)?;
                crate::accounts::directory::keep_readable(tx)?;
                registry.keep_readable(tx)?;
            }
            Ok(folders.adopt(&registry, tx)?)
        })?;
        report(damaged.is_some(), &adopted)
    } else {
        metadata.migrate(SCHEMA)?;
        registry.list()?;
        Vec::new()
    };
    let settings = SettingsStore::new_with_telemetry_identity(metadata.clone(), telemetry_exported);
    Ok(Records {
        settings: Arc::new(settings?),
        accounts: Arc::new(AccountDirectory::new(metadata.clone())?),
        metadata,
        warnings,
    })
}

fn put_aside(root: &ApplicationRootPin) -> Result<(), Failure> {
    let moment = crate::timestamp::now().replace([':', '+'], "-");
    let name = LeafName::new(&format!("{DAMAGED}{moment}.sqlite")).expect("portable name");
    let root = root.directory()?;
    let file = root.open_file(&LeafName::new(FILE).expect("fixed name"))?;
    match file.move_no_replace(&root, &name) {
        Outcome::Applied(_) => Ok(()),
        Outcome::NoEffect { error, .. } => Err(error.into()),
        Outcome::AppliedUnverified(move_) => match move_.reconcile() {
            Resolution::Applied(_) => Ok(()),
            _ => Err(std::io::Error::from(std::io::ErrorKind::Other).into()),
        },
    }
}

fn damaged(root: &ApplicationRootPin) -> std::io::Result<Option<String>> {
    let entries = root.directory()?.entries(MAX_ENTRIES)?;
    let names = entries
        .entries()
        .iter()
        .filter_map(|entry| entry.utf8_name());
    let damaged = names.filter(|name| name.starts_with(DAMAGED));
    Ok(damaged.max().map(str::to_owned))
}

/// Copies every row that can be read. A damaged page ends the reading, so each
/// table is read from both ends.
fn salvage(damaged: &Path, tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let damaged = Connection::open_with_flags(damaged, flags)?;
    let mut tables = tx.prepare(
        "SELECT name FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_axial_%'
         ORDER BY rowid",
    )?;
    let tables = tables
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for table in tables {
        let columns = tx
            .prepare(&format!("SELECT * FROM {table}"))?
            .column_names()
            .collect::<Vec<_>>()
            .join(",");
        let count = columns.split(',').count() + 1;
        let places = vec!["?"; count].join(",");
        let mut insert = tx.prepare(&format!(
            "INSERT OR REPLACE INTO {table}(rowid,{columns}) VALUES({places})"
        ))?;
        for order in ["ASC", "DESC"] {
            let read = format!("SELECT rowid,{columns} FROM {table} ORDER BY rowid {order}");
            let Ok(mut read) = damaged.prepare(&read) else {
                break;
            };
            let Ok(mut rows) = read.query([]) else {
                break;
            };
            let complete = loop {
                let row = match rows.next() {
                    Ok(Some(row)) => row,
                    Ok(None) => break true,
                    Err(_) => break false,
                };
                let values = (0..count).map(|index| row.get(index));
                let Ok(values) = values.collect::<rusqlite::Result<Vec<Value>>>() else {
                    continue;
                };
                if !values.iter().all(whole) {
                    continue;
                }
                match insert.execute(rusqlite::params_from_iter(values)) {
                    Err(error)
                        if error.sqlite_error_code() != Some(ErrorCode::ConstraintViolation) =>
                    {
                        return Err(error);
                    }
                    _ => {}
                }
            };
            if complete {
                break;
            }
        }
    }
    Ok(())
}

/// SQLite does not notice damage inside of a text.
fn whole(value: &Value) -> bool {
    match value {
        Value::Text(text) if text.starts_with(['{', '[']) => {
            serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
        }
        _ => true,
    }
}

fn report(salvaged: bool, adopted: &Adopted) -> Vec<String> {
    let mut warnings = Vec::new();
    if salvaged {
        warnings.push(
            "Axial's records were damaged. It kept everything it could still read. If an account or a setting is missing, add it again."
                .into(),
        );
    }
    match adopted.names.as_slice() {
        [] => {}
        [name] => warnings.push(format!(
            "Axial lost the record of an instance and found it again from its folder: {name}. Check its name and settings."
        )),
        names => warnings.push(format!(
            "Axial lost the records of {} instances and found them again from their folders: {}. Check their names and settings.",
            names.len(),
            names.join(", ")
        )),
    }
    for folder in &adopted.unknown {
        warnings.push(format!(
            "Axial lost the record of an instance and can't tell its game version. Its files are still in {folder}."
        ));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instances::model::{Instance, InstanceId},
        library::{LibraryId, LibraryOpenOutcome},
        settings::ConfigPatch,
    };
    use std::fs;

    fn started<T>(root: &Path, use_records: impl FnOnce(&Records) -> T) -> T {
        let profile = Profile::admit(root).unwrap();
        let id = LibraryId::parse(&profile.id().to_string()).unwrap();
        let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open_with_id(root, id) else {
            panic!("the test profile is in use");
        };
        profile.bind(&library).unwrap();
        library.restore_startup_selection(id).unwrap();
        let records = open(&profile, &library, false).unwrap();
        let result = use_records(&records);
        drop(records);
        library.try_preserve().unwrap();
        result
    }

    fn instances(records: &Records) -> Vec<Instance> {
        let list = Registry::new(records.metadata.clone()).list().unwrap();
        list.into_iter().map(|record| record.instance).collect()
    }

    #[test]
    fn damaged_records_keep_what_can_be_read_and_find_the_instances_again() {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = tempfile::tempdir_in(parent).unwrap();
        let root = root.path().join("profile");
        let file = root.join(FILE);
        let page = started(&root, |records| {
            assert!(records.warnings.is_empty());
            records
                .accounts
                .create_offline_with_preconditions("Player", Default::default())
                .unwrap();
            let patch = ConfigPatch {
                onboarding_done: Some(true),
                ..ConfigPatch::default()
            };
            records.settings.update(patch).unwrap();
            let page = "SELECT rootpage FROM sqlite_schema WHERE name = 'instances'";
            let page = records.metadata.read(|db| -> Result<usize, StorageError> {
                Ok(db.query_row(page, [], |row| row.get(0))?)
            });
            page.unwrap()
        });
        let id = InstanceId::new();
        let folder = root.join("instances").join(id.as_str());
        for name in ["mods", "logs", "saves/World"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::write(folder.join("mods/a.jar"), "a").unwrap();
        fs::write(
            folder.join("logs/latest.log"),
            "[main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.5\n",
        )
        .unwrap();

        let mut bytes = fs::read(&file).unwrap();
        let size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
        bytes[(page - 1) * size..page * size].fill(0x5a);
        fs::write(&file, &bytes).unwrap();
        started(&root, |records| {
            let found = instances(records);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].id, id);
            assert_eq!(found[0].name, "Fabric 1.21.1");
            let accounts = records.accounts.snapshot().unwrap();
            assert_eq!(accounts.active_account().unwrap().display_name, "Player");
            assert!(records.settings.current().unwrap().onboarding_done);
            assert_eq!(records.warnings.len(), 2);
        });

        fs::write(&file, vec![0x5a; bytes.len()]).unwrap();
        started(&root, |records| {
            assert_eq!(instances(records).len(), 1);
            assert!(records.accounts.snapshot().unwrap().accounts.is_empty());
        });
        started(&root, |records| {
            assert_eq!(instances(records).len(), 1);
            assert!(records.warnings.is_empty());
        });
        let kept = fs::read_dir(&root).unwrap().filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(DAMAGED)
        });
        assert_eq!(kept.count(), 2);
    }
}
