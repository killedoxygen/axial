//! Opens the profile's records, also when they are damaged. The damaged file is
//! put aside and what can still be read of it goes into a new one. Instances
//! whose record is lost come back from their folders.
//!
//! Damage is what SQLite reports, or a text that breaks off. A record that is
//! whole but doesn't fit comes from another version of Axial and stays.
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
    library::{GenerationPin, LibraryLifecycle},
    profile::Profile,
    settings::{SettingsError, SettingsStore},
    storage::{
        MetadataStore, SCHEMA, StorageError,
        rusqlite::{self, Connection, ErrorCode, OpenFlags, Row, Transaction, types::Value},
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
    /// A record that this version of Axial doesn't understand.
    Unfit,
    Storage(StorageError),
    Other(String),
}

impl From<StorageError> for Failure {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Corrupt => Self::Damaged,
            // The value is what doesn't fit, not the database.
            StorageError::Sqlite(error) if error.sqlite_error_code().is_none() => Self::Unfit,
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
            SettingsError::Corrupt => Self::Unfit,
            SettingsError::Storage(error) => error.into(),
            error => Self::Other(error.to_string()),
        }
    }
}

impl From<AccountError> for Failure {
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::InvalidStoredData => Self::Unfit,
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
            | InstanceError::InvalidSettings => Self::Unfit,
            error => Self::Other(error.to_string()),
        }
    }
}

pub fn open(
    profile: &Profile,
    library: &LibraryLifecycle,
    telemetry_exported: bool,
) -> Result<Records, String> {
    let root = library.admit().map_err(|error| error.to_string())?;
    let open = || attempt(profile.root(), &root, library, telemetry_exported);
    let result = open()
        .or_else(|failure| match failure {
            Failure::Unfit | Failure::Other(_) => {
                look_for_damage(&profile.root().join(FILE)).and(Err(failure))
            }
            failure => Err(failure),
        })
        .or_else(|failure| match failure {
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
        Failure::Unfit | Failure::Storage(StorageError::InvalidMigration(_)) => format!(
            "This profile was made by another version of Axial, so this one can't open it.\n\nInstall the newest version of Axial to keep using it. To start fresh instead, close Axial, move this folder somewhere else and open Axial again:\n{}",
            shown(profile.root()),
        ),
        Failure::Storage(error) => error.trouble().to_string(),
        Failure::Other(message) => message,
    })
}

fn attempt(
    path: &Path,
    root: &GenerationPin,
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
        metadata.upgrade()?;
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

fn put_aside(root: &GenerationPin) -> Result<(), Failure> {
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

fn damaged(root: &GenerationPin) -> std::io::Result<Option<String>> {
    let entries = root.directory()?.entries(MAX_ENTRIES)?;
    let names = entries
        .entries()
        .iter()
        .filter_map(|entry| entry.utf8_name());
    let damaged = names.filter(|name| name.starts_with(DAMAGED));
    Ok(damaged.max().map(str::to_owned))
}

fn read_only(file: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    Connection::open_with_flags(file, flags)
}

fn tables(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut tables = connection.prepare(
        "SELECT name FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_axial_%'
         ORDER BY rowid",
    )?;
    tables.query_map([], |row| row.get(0))?.collect()
}

fn columns(connection: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let rows = connection.prepare(&format!("SELECT * FROM {table}"))?;
    Ok(rows.column_names().map(str::to_owned).collect())
}

/// The values of a row, if none of them breaks off. SQLite does not notice
/// damage inside of a text.
fn whole(row: &Row<'_>, columns: &[String]) -> Option<Vec<Value>> {
    let values = columns.iter().enumerate().map(|(index, column)| {
        let json = column.ends_with("_json")
            || ["document", "game", "mods", "record", "signs"].contains(&column.as_str());
        let value = row.get(index).ok()?;
        match &value {
            Value::Text(text) if json => serde_json::from_str::<serde::de::IgnoredAny>(text)
                .is_ok()
                .then_some(value),
            _ => Some(value),
        }
    });
    values.collect()
}

fn look_for_damage(file: &Path) -> Result<(), Failure> {
    let records = read_only(file)?;
    for table in tables(&records)? {
        let columns = columns(&records, &table)?;
        let mut rows = records.prepare(&format!("SELECT * FROM {table}"))?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            if whole(row, &columns).is_none() {
                return Err(Failure::Damaged);
            }
        }
    }
    Ok(())
}

/// Copies every row that can be read. A damaged page ends the reading, so each
/// table is read from both ends.
fn salvage(damaged: &Path, tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let damaged = read_only(damaged)?;
    for table in tables(tx)? {
        let mut columns = columns(tx, &table)?;
        columns.insert(0, "rowid".into());
        let places = vec!["?"; columns.len()].join(",");
        let names = columns.join(",");
        let mut insert = tx.prepare(&format!(
            "INSERT OR REPLACE INTO {table}({names}) VALUES({places})"
        ))?;
        for order in ["ASC", "DESC"] {
            let read = format!("SELECT {names} FROM {table} ORDER BY rowid {order}");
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
                let Some(values) = whole(row, &columns) else {
                    continue;
                };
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

/// As the player knows it. Windows has a mark for complete paths that no other program shows.
fn shown(path: &Path) -> String {
    let path = path.display().to_string();
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned(),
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
            "Axial lost the record of an instance and can't tell its game version. Its files are still in {}.",
            shown(folder)
        ));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instances::model::{Instance, InstanceId},
        library::LibraryId,
        settings::ConfigPatch,
    };
    use std::fs;

    fn started<T>(root: &Path, use_records: impl FnOnce(&Records) -> T) -> T {
        opened(root, |records| use_records(&records.unwrap()))
    }

    fn opened<T>(root: &Path, use_records: impl FnOnce(Result<Records, String>) -> T) -> T {
        let profile = Profile::admit(root).unwrap();
        let id = LibraryId::parse(&profile.id().to_string()).unwrap();
        let library = LibraryLifecycle::open_with_id(root, id).unwrap();
        profile.bind(&library).unwrap();
        use_records(open(&profile, &library, false))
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
            let theme = serde_json::json!({"theme": "dark"});
            records.settings.save_interface_preferences(&theme).unwrap();
            let page = "SELECT rootpage FROM sqlite_schema WHERE name = 'instances'";
            let page = records.metadata.read(|db| -> Result<usize, StorageError> {
                Ok(db.query_row(page, [], |row| row.get(0))?)
            });
            page.unwrap()
        });
        let id = InstanceId::new();
        let folder = root.join("instances").join(id.as_str());
        let unfinished = folder.join(".axial-content-change/old/mods");
        for name in ["mods", "logs", "saves/World"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::create_dir_all(&unfinished).unwrap();
        fs::write(folder.join("mods/a.jar"), "a").unwrap();
        fs::write(unfinished.join("b.jar"), "b").unwrap();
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
            assert_eq!(fs::read(folder.join("mods/b.jar")).unwrap(), b"b");
            let accounts = records.accounts.snapshot().unwrap();
            assert_eq!(accounts.active_account().unwrap().display_name, "Player");
            assert!(records.settings.current().unwrap().onboarding_done);
            let theme = records.settings.interface_preferences().unwrap().unwrap();
            assert_eq!(theme["theme"], "dark");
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
        let kept = || {
            let names = fs::read_dir(&root).unwrap();
            let names = names.map(|entry| entry.unwrap().file_name());
            let damaged = names.filter(|name| name.to_string_lossy().starts_with(DAMAGED));
            damaged.count()
        };
        assert_eq!(kept(), 2);

        let settings = |document: &str| {
            let set = format!("UPDATE settings_config SET document = {document}");
            Connection::open(&file).unwrap().execute(&set, []).unwrap();
        };
        settings("json_set(document, '$.from_another_version', 1)");
        opened(&root, |records| {
            let message = records.err().unwrap();
            assert!(message.contains("another version of Axial"), "{message}");
        });
        assert_eq!(kept(), 2);
        settings("substr(document, 1, 40)");
        started(&root, |records| {
            assert_eq!(instances(records).len(), 1);
            assert_eq!(records.warnings.len(), 1);
        });
        assert_eq!(kept(), 3);
    }

    #[test]
    fn a_profile_of_a_newer_axial_is_refused_and_stays_as_it_is() {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = tempfile::tempdir_in(parent).unwrap();
        let root = root.path().join("profile");
        started(&root, |_| ());
        let file = root.join(FILE);
        let change = |sql: &str| Connection::open(&file).unwrap().execute(sql, []).unwrap();
        change("INSERT INTO _axial_schema_migrations(id, sql) VALUES('later.v1', 'later')");
        let newer = fs::read(&file).unwrap();
        opened(&root, |records| {
            let message = records.err().unwrap();
            assert!(message.contains("newest version of Axial"), "{message}");
        });
        assert!(fs::read(&file).unwrap() == newer);
        change("DELETE FROM _axial_schema_migrations WHERE id = 'later.v1'");
        started(&root, |records| assert!(records.warnings.is_empty()));
    }
}
