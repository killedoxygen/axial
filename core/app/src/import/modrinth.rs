//! The Modrinth App. Game folders lie in `profiles`; which version and loader
//! they use is only in the app's database.

use super::{Found, Launcher, Note, moment, notes::Notes, outside::Outside, settings::window};
use crate::storage::rusqlite::{
    Connection, OpenFlags, Row,
    hooks::{AuthAction, AuthContext, Authorization},
};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

const DATABASE: &str = "app.db";
const MAX_PROFILES: usize = 4096;

/// The same database holds the app's sign-ins, so SQLite itself refuses every
/// table and column that is not listed here.
const READABLE: [(&str, &str); 5] = [
    ("settings", "custom_dir"),
    (
        "profiles",
        "path name icon_path game_version mod_loader mod_loader_version last_played
        override_extra_launch_args override_custom_env_vars override_mc_memory_max
        override_mc_game_resolution_x override_mc_game_resolution_y
        override_hook_pre_launch override_hook_wrapper override_hook_post_exit",
    ),
    (
        "instances",
        "id path name icon_path last_played applied_content_set_id",
    ),
    (
        "instance_content_sets",
        "id game_version loader loader_version",
    ),
    ("instance_launch_overrides", "instance_id overrides"),
];

/// Where the player told the app to keep its files instead, and its instances.
type Library = (Option<String>, Vec<ProfileRow>);

struct ProfileRow {
    path: String,
    name: String,
    icon: Option<PathBuf>,
    minecraft: String,
    loader: String,
    loader_version: Option<String>,
    last_played: Option<i64>,
    /// What the player set for this instance alone.
    overrides: Notes,
}

/// All instances, when this is the app's folder.
pub(super) fn instances(root: &Outside) -> Option<io::Result<Vec<Found>>> {
    root.has_file(DATABASE).then(|| read_all(root))
}

fn read_all(root: &Outside) -> io::Result<Vec<Found>> {
    let (moved_to, rows) = read(root)?;
    let home = match moved_to {
        Some(path) => root.elsewhere(Path::new(&path))?,
        None => root.clone(),
    };
    let profiles = match home.folder("profiles") {
        Ok(profiles) => profiles,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    // The app's pictures lie together; older versions kept them with its cache.
    let icons = [
        home.folder("icons"),
        home.folder("caches")
            .and_then(|caches| caches.folder("icons")),
    ];
    let icon = |path: &Path| {
        let name = path.file_name()?.to_str()?;
        icons.iter().flatten().find_map(|icons| icons.picture(name))
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut found = Found::new(Launcher::Modrinth, Some(row.name), &profiles);
            found.picture = row.icon.as_deref().and_then(icon);
            found.last_played = row.last_played.and_then(moment);
            let loader = (row.loader, row.loader_version.unwrap_or_default());
            found.uses(Some(row.minecraft), Some(loader));
            found.java(&row.overrides, "extra_launch_args");
            found.memory(&row.overrides.below("memory"), "maximum", "");
            let size: Option<(Option<i64>, Option<i64>)> = row.overrides.get("game_resolution");
            let (width, height) = size.unwrap_or_default();
            window(&mut found.settings, width, height);
            found.commands(
                &row.overrides.below("hooks"),
                "pre_launch wrapper post_exit",
            );
            let variables: Option<Vec<(String, String)>> = row.overrides.get("custom_env_vars");
            if variables.is_some_and(|all| !all.is_empty()) {
                found.notes.push(Note::StartCommands);
            }
            found.plays_in(&profiles, &[&row.path])
        })
        .collect())
}

fn read(root: &Outside) -> io::Result<Library> {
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
    Err(io::ErrorKind::InvalidData.into())
}

fn open(path: &Path, options: &str) -> crate::storage::rusqlite::Result<Connection> {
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
    let allowed = match context.action {
        // A view could lead from a permitted name to another table.
        _ if context.accessor.is_some() => false,
        AuthAction::Select | AuthAction::Function { .. } => true,
        AuthAction::Read {
            table_name: from,
            column_name: column,
        } => READABLE.iter().any(|(table, columns)| {
            *table == from
                && (column.is_empty() || columns.split_whitespace().any(|name| name == column))
        }),
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

fn library(database: &Connection) -> crate::storage::rusqlite::Result<Library> {
    let moved_to = database
        .query_row("SELECT custom_dir FROM settings LIMIT 1", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .ok()
        .flatten()
        .filter(|folder| !folder.is_empty());
    // Installations from before June 2026 only have the older table.
    let rows = match rows(database, CURRENT) {
        Ok(rows) if !rows.is_empty() => rows,
        newer => rows(database, OLDER).or(newer)?,
    };
    Ok((moved_to, rows))
}

fn rows(database: &Connection, query: &str) -> crate::storage::rusqlite::Result<Vec<ProfileRow>> {
    let read = |row: &Row<'_>| {
        let overrides: Option<String> = row.get(7)?;
        Ok(ProfileRow {
            path: row.get(0)?,
            name: row.get(1)?,
            icon: row.get::<_, Option<String>>(2)?.map(PathBuf::from),
            minecraft: row.get(3)?,
            loader: row.get(4)?,
            loader_version: row.get(5)?,
            last_played: row.get(6)?,
            overrides: overrides
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default(),
        })
    };
    database
        .prepare(query)?
        .query_map([MAX_PROFILES as i64], read)?
        .collect()
}

const CURRENT: &str = "SELECT instances.path, instances.name, instances.icon_path,
        sets.game_version, sets.loader, sets.loader_version, instances.last_played,
        json(overrides.overrides)
    FROM instances
    JOIN instance_content_sets AS sets ON sets.id = instances.applied_content_set_id
    LEFT JOIN instance_launch_overrides AS overrides ON overrides.instance_id = instances.id
    ORDER BY instances.path LIMIT ?1";

/// Puts the older columns into the form that `CURRENT` finds.
const OLDER: &str = "SELECT path, name, icon_path,
        game_version, mod_loader, mod_loader_version, last_played,
        json_object(
            'extra_launch_args', json(override_extra_launch_args),
            'custom_env_vars', json(override_custom_env_vars),
            'memory', json_object('maximum', override_mc_memory_max),
            'game_resolution',
                json_array(override_mc_game_resolution_x, override_mc_game_resolution_y),
            'hooks', json_object(
                'pre_launch', override_hook_pre_launch,
                'wrapper', override_hook_wrapper,
                'post_exit', override_hook_post_exit))
    FROM profiles ORDER BY path LIMIT ?1";

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        import::{Problem, Version},
        library::ApplicationRootPin,
        testing::Fixture,
    };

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
                "CREATE TABLE profiles (path TEXT, name TEXT, icon_path TEXT, game_version TEXT, mod_loader TEXT,
                    mod_loader_version TEXT, last_played INTEGER, override_extra_launch_args JSONB,
                    override_custom_env_vars JSONB, override_mc_memory_max INTEGER,
                    override_mc_game_resolution_x INTEGER, override_mc_game_resolution_y INTEGER,
                    override_hook_pre_launch TEXT, override_hook_wrapper TEXT, override_hook_post_exit TEXT);
                INSERT INTO profiles VALUES ('Cozy', 'Cozy Farm', '/moved/caches/icons/cozy.png', '1.21.1', 'fabric', '0.16.9', 1764000000,
                    jsonb('[\"-Xss2m\", \"-Xmx3G\"]'), jsonb('[]'), 6144, 1280, 720, NULL, NULL, NULL);
                INSERT INTO profiles VALUES ('Gone', 'Gone', NULL, '1.21.1', 'vanilla', NULL, NULL,
                    jsonb('[]'), jsonb('[]'), NULL, NULL, NULL, '', NULL, NULL);",
            )
            .unwrap();
        if newer {
            database
                .execute_batch(
                    "CREATE TABLE instances (id TEXT, path TEXT, name TEXT, icon_path TEXT, last_played INTEGER,
                        applied_content_set_id TEXT);
                    CREATE TABLE instance_content_sets (id TEXT, game_version TEXT, loader TEXT, loader_version TEXT);
                    CREATE TABLE instance_launch_overrides (instance_id TEXT, overrides JSONB);
                    INSERT INTO instances VALUES ('i', 'Cozy', 'Cozy Farm II', NULL, 1765000000, 's');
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
        for folder in ["profiles/Cozy", "caches/icons"] {
            std::fs::create_dir_all(home.path().join(folder)).unwrap();
        }
        std::fs::write(home.path().join("caches/icons/cozy.png"), "").unwrap();
        let app = database(&home.path().join(DATABASE), newer);
        (fixture, home, app, root)
    }

    #[test]
    fn both_generations_of_the_database_are_read_while_the_app_runs() {
        for newer in [false, true] {
            let (_fixture, home, database, root) = sample(newer);
            for app_runs in [true, false] {
                if !app_runs {
                    database
                        .pragma_update(None, "wal_checkpoint", "TRUNCATE")
                        .unwrap();
                }
                let app = Outside::open(&root, home.path()).unwrap();
                let found = instances(&app).unwrap().unwrap();
                let cozy = &found[0];
                if newer {
                    assert_eq!(found.len(), 1);
                    assert_eq!(cozy.name, "Cozy Farm II");
                    assert_eq!(cozy.version, Version::new("1.21.4".into(), None));
                    assert_eq!(cozy.settings.max_memory_mb, 4096);
                    assert_eq!(cozy.notes, [Note::StartCommands]);
                } else {
                    let loader = Some(("fabric".into(), "0.16.9".into()));
                    assert_eq!(cozy.version, Version::new("1.21.1".into(), loader));
                    assert_eq!(cozy.path, home.path().join("profiles/Cozy"));
                    let icon = home.path().join("caches/icons/cozy.png");
                    assert_eq!(cozy.picture, Some(icon));
                    assert_eq!(cozy.settings.max_memory_mb, 6144);
                    assert_eq!(cozy.settings.extra_jvm_args, "-Xss2m");
                    assert_eq!(cozy.settings.window_width, 1280);
                    assert!(cozy.notes.is_empty());
                    assert_eq!(found[1].version, Err(Problem::NoGameFolder));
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
