//! The profile's database. Each feature has its own tables and queries.
//!
//! Callbacks block and must be short: no network, no processes, no waiting and no
//! second call to this store. Async callers use `spawn_blocking`.

use axial_fs::FileTrouble;
use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub use rusqlite;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};

pub type StorageResult<T> = Result<T, StorageError>;

/// Each name is unique and stays the same. The text of an applied migration is
/// kept and compared, so editing one is refused.
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub id: &'static str,
    pub sql: &'static str,
}

/// All tables, in the order in which they depend on each other.
pub const SCHEMA: &[Migration] = &[
    crate::settings::SETTINGS_MIGRATION,
    crate::settings::INTERFACE_MIGRATION,
    crate::accounts::directory::MIGRATION,
    crate::instances::directory::MIGRATION,
    crate::instances::create::MIGRATION,
    crate::install::queue::MIGRATION,
    crate::content::install::MIGRATION,
    crate::skins::store::MIGRATION,
    crate::launch::GAMES_MIGRATION,
    crate::launch::reports::REPORT_MIGRATION,
    crate::launch::delivery::MIGRATION,
    crate::launch::linking::MIGRATION,
    crate::faults::finder::MIGRATION,
    crate::guard::MIGRATION,
];

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("metadata is corrupt; the existing files were preserved")]
    Corrupt,
    #[error("metadata is busy")]
    Busy,
    #[error("metadata execution exceeded its time or instruction budget")]
    BudgetExceeded,
    #[error("metadata mutation is closed after an unresolved storage failure")]
    Closed,
    #[error("metadata owner was interrupted during a transaction")]
    Poisoned,
    #[error("invalid or changed metadata migration: {0}")]
    InvalidMigration(String),
    #[error("metadata database belongs to another application")]
    WrongApplication,
    #[error("metadata callback left an unowned transaction")]
    UnownedTransaction,
    #[error("invalid metadata execution limits")]
    InvalidLimits,
    #[error("metadata database failed: {0}")]
    Sqlite(rusqlite::Error),
}

impl StorageError {
    /// What the player can do about it.
    pub fn trouble(&self) -> FileTrouble {
        let error = match self {
            Self::Sqlite(error) => error,
            Self::Busy => return FileTrouble::InUse,
            _ => return FileTrouble::Unknown,
        };
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => FileTrouble::DiskFull,
            Some(rusqlite::ErrorCode::PermissionDenied | rusqlite::ErrorCode::ReadOnly) => {
                FileTrouble::NotAllowed
            }
            _ => FileTrouble::Unknown,
        }
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Self::Corrupt
            }
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::Busy
            }
            Some(rusqlite::ErrorCode::OperationInterrupted) => Self::BudgetExceeded,
            _ => Self::Sqlite(error),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StorageLimits {
    pub(crate) busy_timeout: Duration,
    pub(crate) execution_timeout: Duration,
    pub(crate) max_vm_instructions: u64,
}

impl Default for StorageLimits {
    fn default() -> Self {
        Self {
            busy_timeout: Duration::from_millis(750),
            execution_timeout: Duration::from_secs(30),
            max_vm_instructions: 100_000_000,
        }
    }
}

/// One connection, so transactions run one after another.
#[derive(Debug)]
pub struct MetadataStore {
    connection: Mutex<Connection>,
    mutation_closed: AtomicBool,
    limits: StorageLimits,
}

const APPLICATION_ID: i64 = 0x4158_4952; // AXIR.
const MIGRATION_TABLE: &str = "CREATE TABLE IF NOT EXISTS _axial_schema_migrations (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(id) BETWEEN 1 AND 128),
    sql TEXT NOT NULL CHECK(length(sql) BETWEEN 1 AND 1048576)
) STRICT;";

impl MetadataStore {
    /// The folder must exist. A damaged file is not replaced, and a link in its
    /// place is refused.
    pub fn open(path: impl AsRef<Path>) -> StorageResult<Self> {
        Self::open_with_limits(path, StorageLimits::default())
    }

    pub(crate) fn open_with_limits(
        path: impl AsRef<Path>,
        limits: StorageLimits,
    ) -> StorageResult<Self> {
        Self::validate_limits(limits)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let connection = Connection::open_with_flags(path, flags)?;
        Self::initialize(connection, limits, false)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> StorageResult<Self> {
        Self::in_memory_with_limits(StorageLimits::default())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn in_memory_with_limits(limits: StorageLimits) -> StorageResult<Self> {
        Self::validate_limits(limits)?;
        Self::initialize(Connection::open_in_memory()?, limits, true)
    }

    fn validate_limits(limits: StorageLimits) -> StorageResult<()> {
        if limits.busy_timeout > Duration::from_secs(30)
            || limits.execution_timeout.is_zero()
            || limits.execution_timeout > Duration::from_secs(30)
            || limits.max_vm_instructions < 1_000
        {
            return Err(StorageError::InvalidLimits);
        }
        Ok(())
    }

    fn initialize(
        mut connection: Connection,
        limits: StorageLimits,
        memory: bool,
    ) -> StorageResult<Self> {
        connection.busy_timeout(limits.busy_timeout)?;
        let budget = ExecutionBudget::new(&mut connection, limits)?;
        Self::configure(&budget, memory)?;
        drop(budget);
        Ok(Self {
            connection: Mutex::new(connection),
            mutation_closed: AtomicBool::new(false),
            limits,
        })
    }

    fn configure(connection: &Connection, memory: bool) -> StorageResult<()> {
        // Check before any pragma that changes the file. `rescue` deals with a
        // damaged one.
        verify_integrity(connection)?;
        let application_id: i64 =
            connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
        if application_id != 0 && application_id != APPLICATION_ID {
            return Err(StorageError::WrongApplication);
        }
        if application_id == 0 {
            let user_objects: i64 = connection.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )?;
            if user_objects != 0 {
                return Err(StorageError::WrongApplication);
            }
        }
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "trusted_schema", false)?;
        connection.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        // WAL needs shared memory, which not every file system has.
        let mode: String = connection.pragma_update_and_check(
            None,
            "journal_mode",
            if memory { "MEMORY" } else { "DELETE" },
            |row| row.get(0),
        )?;
        if !mode.eq_ignore_ascii_case(if memory { "memory" } else { "delete" }) {
            return Err(StorageError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        if application_id == 0 {
            connection.pragma_update(None, "application_id", APPLICATION_ID)?;
        }
        Ok(())
    }

    pub fn is_mutation_closed(&self) -> bool {
        self.mutation_closed.load(Ordering::Acquire)
    }

    fn lock(&self) -> StorageResult<MutexGuard<'_, Connection>> {
        self.connection.lock().map_err(|_| {
            self.mutation_closed.store(true, Ordering::Release);
            StorageError::Poisoned
        })
    }

    /// Only reads. A transaction must end inside the callback, and the settings
    /// of the connection must stay.
    pub fn read<T, E>(&self, read: impl FnOnce(&Connection) -> Result<T, E>) -> Result<T, E>
    where
        E: From<StorageError>,
    {
        let mut connection = self.lock().map_err(E::from)?;
        let budget = ExecutionBudget::new(&mut connection, self.limits).map_err(E::from)?;
        budget
            .pragma_update(None, "query_only", true)
            .map_err(StorageError::from)
            .map_err(E::from)?;
        let result = read(&budget);
        drop(budget);
        if !connection.is_autocommit() {
            let _ = connection.execute_batch("ROLLBACK");
            self.mutation_closed.store(true, Ordering::Release);
            let _ = connection.pragma_update(None, "query_only", false);
            return Err(StorageError::UnownedTransaction.into());
        }
        if let Err(error) = connection.pragma_update(None, "query_only", false) {
            self.mutation_closed.store(true, Ordering::Release);
            return Err(StorageError::from(error).into());
        }
        if result.is_err() {
            self.check_after_failed_callback(&mut connection);
        }
        result
    }

    /// One statement of its own. Returns how many rows it changed.
    pub fn execute(&self, sql: &str, values: impl rusqlite::Params) -> StorageResult<usize> {
        self.transaction(|transaction| Ok(transaction.execute(sql, values)?))
    }

    /// Runs one transaction and commits it if the result is `Ok`.
    pub fn transaction<T, E>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StorageError>,
    {
        let mut connection = self.lock().map_err(E::from)?;
        if self.is_mutation_closed() {
            return Err(StorageError::Closed.into());
        }
        let budget = ExecutionBudget::new(&mut connection, self.limits).map_err(E::from)?;
        // The budget borrows the connection, so this needs an unchecked
        // transaction. The mutex keeps everyone else out.
        let transaction = match Transaction::new_unchecked(&budget, TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) => {
                let error = StorageError::from(error);
                if matches!(error, StorageError::Corrupt) {
                    self.mutation_closed.store(true, Ordering::Release);
                }
                return Err(error.into());
            }
        };
        let result = match write(&transaction) {
            Ok(value) => transaction
                .commit()
                .map(|()| value)
                .map_err(StorageError::from)
                .map_err(E::from),
            Err(error) => {
                // With a full disk SQLite has already undone everything itself.
                if transaction.finish().is_err() {
                    self.mutation_closed.store(true, Ordering::Release);
                }
                Err(error)
            }
        };
        drop(budget);
        if result.is_err() {
            self.check_after_failed_callback(&mut connection);
        }
        // A callback that ended the transaction itself closes the database for
        // writing.
        if !connection.is_autocommit() {
            let _ = connection.execute_batch("ROLLBACK");
            self.mutation_closed.store(true, Ordering::Release);
            return Err(StorageError::UnownedTransaction.into());
        }
        result
    }

    /// Applies all of these or none, and skips those that were applied before.
    pub fn migrate(&self, migrations: &[Migration]) -> StorageResult<()> {
        let mut ids = HashSet::new();
        for migration in migrations {
            if migration.id.is_empty()
                || migration.id.len() > 128
                || !migration
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                || migration.sql.is_empty()
                || migration.sql.len() > 1_048_576
                || !ids.insert(migration.id)
            {
                return Err(StorageError::InvalidMigration(migration.id.to_owned()));
            }
        }
        self.transaction(|transaction| Self::migrate_in(transaction, migrations))
    }

    /// Applies what is new in the application schema. A database that already holds more comes
    /// from a newer Axial, whose tables this one could misread.
    pub(crate) fn upgrade(&self) -> StorageResult<()> {
        self.transaction(|transaction| {
            let mut applied = transaction.prepare("SELECT id FROM _axial_schema_migrations")?;
            for id in applied.query_map([], |row| row.get::<_, String>(0))? {
                let id = id?;
                if !SCHEMA.iter().any(|known| known.id == id) {
                    return Err(StorageError::InvalidMigration(id));
                }
            }
            Self::migrate_in(transaction, SCHEMA)
        })
    }

    /// No schema was ever applied.
    pub(crate) fn is_new(&self) -> StorageResult<bool> {
        let schema = "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = '_axial_schema_migrations')";
        self.read(|connection| Ok(connection.query_row(schema, [], |row| row.get(0))?))
    }

    /// The caller's transaction applies the schema together with its first rows.
    pub(crate) fn migrate_in(
        transaction: &Transaction<'_>,
        migrations: &[Migration],
    ) -> StorageResult<()> {
        transaction.execute_batch(MIGRATION_TABLE)?;
        for migration in migrations {
            let applied: Option<String> = transaction
                .query_row(
                    "SELECT sql FROM _axial_schema_migrations WHERE id = ?1",
                    [migration.id],
                    |row| row.get(0),
                )
                .optional()?;
            match applied {
                Some(sql) if sql == migration.sql => continue,
                Some(_) => return Err(StorageError::InvalidMigration(migration.id.to_owned())),
                None => {}
            }
            transaction.execute_batch(migration.sql)?;
            transaction.execute(
                "INSERT INTO _axial_schema_migrations (id, sql) VALUES (?1, ?2)",
                (migration.id, migration.sql),
            )?;
        }
        Ok(())
    }

    fn check_after_failed_callback(&self, connection: &mut Connection) {
        // The feature's error can hide that SQLite found damage, so the file is
        // checked here.
        let verified = ExecutionBudget::new(connection, self.limits)
            .and_then(|budget| verify_integrity(&budget));
        if verified.is_err() {
            self.mutation_closed.store(true, Ordering::Release);
        }
    }
}

fn verify_integrity(connection: &Connection) -> StorageResult<()> {
    let status: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if status != "ok" {
        return Err(StorageError::Corrupt);
    }
    Ok(())
}

/// Limits how long SQLite may take while it holds the connection.
struct ExecutionBudget<'a>(&'a mut Connection);

impl std::ops::Deref for ExecutionBudget<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.0
    }
}

impl<'a> ExecutionBudget<'a> {
    fn new(connection: &'a mut Connection, limits: StorageLimits) -> StorageResult<Self> {
        let started = Instant::now();
        let mut instructions = 0_u64;
        connection.progress_handler(
            1_000,
            Some(move || {
                instructions = instructions.saturating_add(1_000);
                instructions > limits.max_vm_instructions
                    || started.elapsed() >= limits.execution_timeout
            }),
        )?;
        Ok(Self(connection))
    }
}

impl Drop for ExecutionBudget<'_> {
    fn drop(&mut self) {
        let _ = self.0.progress_handler(0, None::<fn() -> bool>);
    }
}

#[cfg(test)]
mod tests;
