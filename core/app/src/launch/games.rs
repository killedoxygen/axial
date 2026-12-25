//! What the next start has to know about the games that run, and where the
//! player last went with them.

use super::{quick_play::QuickPlay, reports::LaunchProofScenario};
use crate::{
    instances::model::InstanceId,
    storage::{MetadataStore, Migration, StorageError, StorageResult, rusqlite::params},
};
use axial_minecraft::process::ProcessIdentity;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const GAMES_MIGRATION: Migration = Migration {
    id: "running_games.v1",
    sql: "CREATE TABLE running_games (
        session_id TEXT PRIMARY KEY NOT NULL,
        game TEXT NOT NULL
    ) STRICT;
    CREATE TABLE quick_play_targets (
        instance_id TEXT NOT NULL REFERENCES instances(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK(kind IN ('world','server')),
        version_id TEXT NOT NULL,
        target TEXT NOT NULL,
        PRIMARY KEY (instance_id, kind)
    ) STRICT;",
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Game {
    pub session_id: String,
    pub instance_id: InstanceId,
    pub version_id: String,
    pub launched_at: String,
    pub scenario: LaunchProofScenario,
    pub quick_play: Option<QuickPlay>,
    /// Missing until the process runs.
    pub process: Option<GameProcess>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct GameProcess {
    pub identity: ProcessIdentity,
    pub started_at_ms: u64,
    /// The launch that it came up with. Unknown if Axial ended right after the start.
    pub runtime: Option<String>,
}

/// A row stays from just before the process starts until the session ends, so
/// each one that a start finds is a game that Axial left behind.
#[derive(Clone)]
pub(super) struct GameStore {
    metadata: Arc<MetadataStore>,
}

impl GameStore {
    pub(super) fn new(metadata: Arc<MetadataStore>) -> Self {
        Self { metadata }
    }

    pub(super) fn save(&self, game: &Game) -> StorageResult<()> {
        self.metadata
            .execute(
                "INSERT INTO running_games(session_id, game) VALUES(?1, ?2)
                 ON CONFLICT(session_id) DO UPDATE SET game=excluded.game",
                params![game.session_id, json(game)?],
            )
            .map(drop)
    }

    pub(super) fn all(&self) -> StorageResult<Vec<Game>> {
        self.metadata.read(|db| {
            let mut query = db.prepare("SELECT game FROM running_games ORDER BY rowid")?;
            let games = query.query_map([], |row| row.get::<_, String>(0))?;
            let games = games.collect::<Result<Vec<_>, _>>()?;
            // Another version of Axial may have written a row.
            Ok(games
                .iter()
                .filter_map(|game| serde_json::from_str(game).ok())
                .collect())
        })
    }

    pub(super) fn remove(&self, session_id: &str) -> StorageResult<()> {
        self.metadata
            .execute(
                "DELETE FROM running_games WHERE session_id=?1",
                [session_id],
            )
            .map(drop)
    }

    /// Remembers where the game went, if it was sent somewhere and got there.
    pub(super) fn arrived(&self, game: &Game) -> StorageResult<()> {
        let Some(target) = &game.quick_play else {
            return Ok(());
        };
        let kind = match target {
            QuickPlay::World { .. } => "world",
            QuickPlay::Server { .. } => "server",
        };
        self.metadata
            .execute(
                "INSERT INTO quick_play_targets(instance_id, kind, version_id, target)
                 VALUES(?1, ?2, ?3, ?4) ON CONFLICT(instance_id, kind)
                 DO UPDATE SET version_id=excluded.version_id, target=excluded.target",
                params![
                    game.instance_id.as_str(),
                    kind,
                    game.version_id,
                    json(target)?
                ],
            )
            .map(drop)
    }

    /// The world and the server that the player last went to directly.
    pub(super) fn targets(&self, id: &InstanceId, version: &str) -> StorageResult<Vec<QuickPlay>> {
        self.metadata.read(|db| {
            let mut query = db.prepare(
                "SELECT target FROM quick_play_targets
                 WHERE instance_id=?1 AND version_id=?2 ORDER BY kind DESC",
            )?;
            let targets = query.query_map([id.as_str(), version], |row| row.get::<_, String>(0))?;
            targets
                .map(|target| serde_json::from_str(&target?).map_err(|_| StorageError::Corrupt))
                .collect()
        })
    }
}

fn json(value: &impl Serialize) -> StorageResult<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Corrupt)
}
