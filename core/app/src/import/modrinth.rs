//! The Modrinth App. Game folders lie in `profiles`; which version and loader
//! they use is only in the app's database.

use super::{
    Found, Launcher, Note, Problem, Settings, Version, clean_loader_version,
    outside::Outside,
    settings::{split_memory, window},
};
use crate::storage::rusqlite::{
    Connection, OpenFlags, Row,
    hooks::{AuthAction, AuthContext, Authorization},
};
use axial_minecraft::LoaderComponentId;
use serde::Deserialize;
use std::{io, path::PathBuf, time::Duration};

const DATABASE: &str = "app.db";
const MAX_PROFILES: usize = 4096;

/// The same database holds the app's sign-ins, so SQLite itself refuses every
/// table and column that is not listed here.
const READABLE: [(&str, &[&str]); 5] = [
    ("settings", &["custom_dir"]),
    (
        "profiles",
        &[
            "path",
            "name",
            "game_version",
            "mod_loader",
            "mod_loader_version",
            "last_played",
            "override_extra_launch_args",
            "override_custom_env_vars",
            "override_mc_memory_max",
            "override_mc_game_resolution_x",
            "override_mc_game_resolution_y",
            "override_hook_pre_launch",
            "override_hook_wrapper",
            "override_hook_post_exit",
        ],
    ),
    (
        "instances",
        &[
            "id",
            "path",
            "name",
            "last_played",
            "applied_content_set_id",
        ],
    ),
    (
        "instance_content_sets",
        &["id", "game_version", "loader", "loader_version"],
    ),
    ("instance_launch_overrides", &["instance_id", "overrides"]),
];

pub(super) fn is_root(folder: &Outside) -> bool {
    folder.has_file(DATABASE)
}

pub(super) struct Library {
    /// Where the player told the app to keep its files instead.
    pub moved_to: Option<PathBuf>,
    rows: Vec<ProfileRow>,
}

struct ProfileRow {
    path: String,
    name: String,
    minecraft: String,
    loader: String,
    loader_version: Option<String>,
    last_played: Option<i64>,
    settings: Settings,
    start_commands: bool,
}

pub(super) fn read(root: &Outside) -> io::Result<Library> {
    // Opening it here proves that it is a plain file in this folder.
    root.file(DATABASE)?;
    let changes = root
        .file(&format!("{DATABASE}-wal"))
        .and_then(|file| file.revision())
        .is_ok_and(|revision| revision.size() > 0);
    let path = root.path().join(DATABASE);
    // Without pending changes the main file is complete and nothing else has to
    // be touched. Otherwise SQLite reads the changes too, still read-only.
    let options: &[&str] = if changes {
        &["mode=ro&readonly_shm=1", "mode=ro&immutable=1"]
    } else {
        &["mode=ro&immutable=1"]
    };
    let mut last = None;
    for options in options {
        match open(&path, options).and_then(|database| library(&database)) {
            Ok(library) => return Ok(library),
            Err(error) => last = Some(error),
        }
    }
    let error = last.expect("at least one way to open the database");
    tracing::debug!(code = ?error.sqlite_error_code(), "the Modrinth App's database is not readable");
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "the launcher's database is not readable",
    ))
}

fn open(path: &std::path::Path, options: &str) -> crate::storage::rusqlite::Result<Connection> {
    let mut address = url::Url::from_file_path(path)
        .map_err(|()| crate::storage::rusqlite::Error::InvalidPath(path.to_owned()))?;
    address.set_query(Some(options));
    let mut database = Connection::open_with_flags(
        address.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    database.busy_timeout(Duration::from_secs(2))?;
    // A damaged or hostile file must not keep a query running.
    let mut steps = 0;
    database.progress_handler(
        1_000_000,
        Some(move || {
            steps += 1;
            steps > 100
        }),
    )?;
    database.authorizer(Some(allow_instance_tables))?;
    Ok(database)
}

fn allow_instance_tables(context: AuthContext<'_>) -> Authorization {
    match context.action {
        // A view could lead from a permitted name to another table.
        _ if context.accessor.is_some() => Authorization::Deny,
        AuthAction::Select | AuthAction::Function { .. } => Authorization::Allow,
        AuthAction::Read {
            table_name,
            column_name,
        } => {
            let known = READABLE
                .iter()
                .find(|(table, _)| *table == table_name)
                .is_some_and(|(_, columns)| {
                    column_name.is_empty() || columns.contains(&column_name)
                });
            if known {
                Authorization::Allow
            } else {
                Authorization::Deny
            }
        }
        _ => Authorization::Deny,
    }
}

fn library(database: &Connection) -> crate::storage::rusqlite::Result<Library> {
    let moved_to = database
        .query_row("SELECT custom_dir FROM settings LIMIT 1", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .ok()
        .flatten()
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from);
    // Installations from before June 2026 only have the older table.
    let rows = match rows(database, CURRENT, current) {
        Ok(rows) if !rows.is_empty() => rows,
        newer => rows(database, OLDER, older).or(newer)?,
    };
    Ok(Library { moved_to, rows })
}

fn rows(
    database: &Connection,
    query: &str,
    read: fn(&Row<'_>) -> crate::storage::rusqlite::Result<ProfileRow>,
) -> crate::storage::rusqlite::Result<Vec<ProfileRow>> {
    database
        .prepare(query)?
        .query_map([MAX_PROFILES as i64], read)?
        .collect()
}

const CURRENT: &str = "SELECT instances.path, instances.name, sets.game_version, sets.loader,
        sets.loader_version, instances.last_played, json(overrides.overrides)
    FROM instances
    JOIN instance_content_sets AS sets ON sets.id = instances.applied_content_set_id
    LEFT JOIN instance_launch_overrides AS overrides ON overrides.instance_id = instances.id
    ORDER BY instances.path LIMIT ?1";

const OLDER: &str = "SELECT path, name, game_version, mod_loader, mod_loader_version, last_played,
        json(override_extra_launch_args), override_mc_memory_max,
        override_mc_game_resolution_x, override_mc_game_resolution_y,
        json_array_length(override_custom_env_vars) > 0
            OR COALESCE(override_hook_pre_launch, override_hook_wrapper, override_hook_post_exit, '') <> ''
    FROM profiles ORDER BY path LIMIT ?1";

#[derive(Default, Deserialize)]
#[serde(default)]
struct Overrides {
    extra_launch_args: Option<Vec<String>>,
    custom_env_vars: Option<Vec<(String, String)>>,
    memory: Option<Memory>,
    game_resolution: Option<(i64, i64)>,
    hooks: Hooks,
}

#[derive(Deserialize)]
struct Memory {
    maximum: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Hooks {
    pre_launch: Option<String>,
    wrapper: Option<String>,
    post_exit: Option<String>,
}

fn current(row: &Row<'_>) -> crate::storage::rusqlite::Result<ProfileRow> {
    let overrides = row
        .get::<_, Option<String>>(6)?
        .and_then(|json| serde_json::from_str::<Overrides>(&json).ok())
        .unwrap_or_default();
    let hooks = &overrides.hooks;
    Ok(ProfileRow {
        path: row.get(0)?,
        name: row.get(1)?,
        minecraft: row.get(2)?,
        loader: row.get(3)?,
        loader_version: row.get(4)?,
        last_played: row.get(5)?,
        start_commands: overrides
            .custom_env_vars
            .is_some_and(|variables| !variables.is_empty())
            || [&hooks.pre_launch, &hooks.wrapper, &hooks.post_exit]
                .into_iter()
                .flatten()
                .any(|command| !command.is_empty()),
        settings: settings(
            overrides.extra_launch_args.unwrap_or_default(),
            overrides.memory.map(|memory| memory.maximum),
            overrides.game_resolution,
        ),
    })
}

fn older(row: &Row<'_>) -> crate::storage::rusqlite::Result<ProfileRow> {
    let arguments = row
        .get::<_, Option<String>>(6)?
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default();
    let width: Option<i64> = row.get(8)?;
    let height: Option<i64> = row.get(9)?;
    Ok(ProfileRow {
        path: row.get(0)?,
        name: row.get(1)?,
        minecraft: row.get(2)?,
        loader: row.get(3)?,
        loader_version: row.get(4)?,
        last_played: row.get(5)?,
        settings: settings(arguments, row.get(7)?, width.zip(height)),
        start_commands: row.get::<_, Option<bool>>(10)?.unwrap_or(false),
    })
}

fn settings(
    arguments: Vec<String>,
    memory: Option<i64>,
    resolution: Option<(i64, i64)>,
) -> Settings {
    let mut settings = Settings::default();
    split_memory(
        &shlex::try_join(arguments.iter().map(String::as_str)).unwrap_or_default(),
        &mut settings,
    );
    settings.set_memory(memory, None);
    if let Some((width, height)) = resolution {
        window(Some(width), Some(height), &mut settings);
    }
    settings
}

impl Library {
    pub(super) fn instances(self, profiles: &Outside) -> Vec<Found> {
        self.rows
            .into_iter()
            .map(|row| {
                let folder = profiles.folder(&row.path);
                let mut found = Found::new(
                    Launcher::Modrinth,
                    row.name,
                    folder.as_ref().map_or_else(
                        |_| profiles.path().to_owned(),
                        |folder| folder.path().to_owned(),
                    ),
                );
                found.version = if folder.is_err() {
                    Version::Unknown(Problem::NoGameFolder)
                } else {
                    version(row.minecraft, &row.loader, row.loader_version)
                        .unwrap_or_else(Version::Unknown)
                };
                found.last_played = row.last_played.and_then(super::moment);
                found.settings = row.settings;
                if row.start_commands {
                    found.notes.push(Note::StartCommands);
                }
                found
            })
            .collect()
    }
}

fn version(
    minecraft: String,
    loader: &str,
    loader_version: Option<String>,
) -> Result<Version, Problem> {
    let component = match loader {
        "vanilla" => return Version::known(minecraft, None),
        "forge" => LoaderComponentId::Forge,
        "neoforge" => LoaderComponentId::NeoForge,
        "fabric" => LoaderComponentId::Fabric,
        "quilt" => LoaderComponentId::Quilt,
        other => return Err(Problem::Loader(other.to_owned())),
    };
    let version = clean_loader_version(&loader_version.ok_or(Problem::Damaged)?, &minecraft);
    Version::known(minecraft, Some((component, version)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{library::ApplicationRootPin, testing::Fixture};
    use std::path::Path;

    const SIGN_INS: &str =
        "CREATE TABLE minecraft_users (uuid TEXT, access_token TEXT, refresh_token TEXT);
        INSERT INTO minecraft_users VALUES ('u', 'SECRET', 'SECRET');
        CREATE TABLE settings (id INTEGER, theme TEXT, custom_dir TEXT);
        INSERT INTO settings VALUES (0, 'dark', NULL);";

    /// The tables of the app from before and after June 2026, cut down to the
    /// columns that matter here.
    pub(in crate::import) fn database(path: &Path, newer: bool) -> Connection {
        let database = Connection::open(path).unwrap();
        database.pragma_update(None, "journal_mode", "WAL").unwrap();
        database.execute_batch(SIGN_INS).unwrap();
        database
            .execute_batch(
                "CREATE TABLE profiles (path TEXT, name TEXT, game_version TEXT, mod_loader TEXT,
                    mod_loader_version TEXT, last_played INTEGER, override_extra_launch_args JSONB,
                    override_custom_env_vars JSONB, override_mc_memory_max INTEGER,
                    override_mc_game_resolution_x INTEGER, override_mc_game_resolution_y INTEGER,
                    override_hook_pre_launch TEXT, override_hook_wrapper TEXT, override_hook_post_exit TEXT);
                INSERT INTO profiles VALUES ('Cozy', 'Cozy Farm', '1.21.1', 'fabric', '0.16.9', 1764000000,
                    jsonb('[\"-Xss2m\", \"-Xmx3G\"]'), jsonb('[]'), 6144, 1280, 720, NULL, NULL, NULL);
                INSERT INTO profiles VALUES ('Gone', 'Gone', '1.21.1', 'vanilla', NULL, NULL,
                    jsonb('[]'), jsonb('[]'), NULL, NULL, NULL, '', NULL, NULL);",
            )
            .unwrap();
        if newer {
            database
                .execute_batch(
                    "CREATE TABLE instances (id TEXT, path TEXT, name TEXT, last_played INTEGER,
                        applied_content_set_id TEXT);
                    CREATE TABLE instance_content_sets (id TEXT, game_version TEXT, loader TEXT, loader_version TEXT);
                    CREATE TABLE instance_launch_overrides (instance_id TEXT, overrides JSONB);
                    INSERT INTO instances VALUES ('i', 'Cozy', 'Cozy Farm II', 1765000000, 's');
                    INSERT INTO instance_content_sets VALUES ('s', '1.21.4', 'vanilla', NULL);
                    INSERT INTO instance_launch_overrides VALUES ('i', jsonb('{\"memory\":{\"maximum\":4096},
                        \"hooks\":{\"pre_launch\":\"backup.sh\"}}'));",
                )
                .unwrap();
        }
        database
    }

    fn sample(newer: bool) -> (Fixture, tempfile::TempDir, Connection, ApplicationRootPin) {
        let fixture = Fixture::new();
        let root = fixture.library.admit_application_root().unwrap();
        let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        std::fs::create_dir_all(home.path().join("profiles/Cozy")).unwrap();
        let app = database(&home.path().join(DATABASE), newer);
        (fixture, home, app, root)
    }

    #[test]
    fn both_generations_of_the_database_are_read_while_the_app_runs() {
        for newer in [false, true] {
            let (_fixture, home, app, root) = sample(newer);
            for app_runs in [true, false] {
                if !app_runs {
                    app.pragma_update(None, "wal_checkpoint", "TRUNCATE")
                        .unwrap();
                }
                let folder = Outside::open(&root, home.path()).unwrap();
                let found = read(&folder)
                    .unwrap()
                    .instances(&folder.folder("profiles").unwrap());
                let cozy = &found[0];
                if newer {
                    assert_eq!(found.len(), 1);
                    assert_eq!(cozy.name, "Cozy Farm II");
                    assert_eq!(cozy.version, Version::known("1.21.4".into(), None).unwrap());
                    assert_eq!(cozy.settings.max_memory_mb, 4096);
                    assert_eq!(cozy.notes, [Note::StartCommands]);
                } else {
                    let loader = Some((LoaderComponentId::Fabric, "0.16.9".to_owned()));
                    assert_eq!(
                        cozy.version,
                        Version::known("1.21.1".into(), loader).unwrap()
                    );
                    assert_eq!(cozy.path, home.path().join("profiles/Cozy"));
                    assert_eq!(cozy.settings.max_memory_mb, 6144);
                    assert_eq!(cozy.settings.java_arguments, "-Xss2m");
                    assert_eq!(cozy.settings.window_width, 1280);
                    assert!(cozy.notes.is_empty());
                    assert_eq!(found[1].version, Version::Unknown(Problem::NoGameFolder));
                }
            }
        }
    }

    #[test]
    fn sign_ins_in_the_same_database_are_refused_by_sqlite() {
        let (_fixture, home, app, _root) = sample(true);
        app.execute_batch("CREATE VIEW leak AS SELECT access_token AS name FROM minecraft_users;")
            .unwrap();
        let reader = open(&home.path().join(DATABASE), "mode=ro").unwrap();
        for query in [
            "SELECT access_token FROM minecraft_users",
            "SELECT count(*) FROM minecraft_users",
            "SELECT theme FROM settings",
            "SELECT name FROM leak",
            "SELECT sql FROM sqlite_schema",
            "SELECT name FROM instances UNION SELECT refresh_token FROM minecraft_users",
            "ATTACH DATABASE ':memory:' AS other",
            "PRAGMA journal_mode",
        ] {
            assert!(reader.prepare(query).is_err(), "{query}");
        }
        assert!(reader.prepare("SELECT custom_dir FROM settings").is_ok());
        assert!(reader.prepare("DELETE FROM instances").is_err());
    }
}
