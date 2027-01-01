//! Feature-owned SQLite schema and queries for the saved skin library.

use std::sync::Arc;

use crate::accounts::model::AccountId;
use crate::media::{SKIN_PNG_MAX_BYTES, SkinVariant, skin_pixels, texture_key};
use crate::storage::{MetadataStore, Migration, StorageError, rusqlite};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::library::{
    DEFAULT_SKIN_SOURCE, SavedSkinDeleteResult, SavedSkinRecord, SkinLibraryError, portable_token,
    validate_cape_id, validate_name, validate_texture_key,
};

pub const MAX_SAVED_SKINS: usize = 32_768;
pub const MAX_TOTAL_PNG_BYTES: u64 = 512 * 1024 * 1024;

/// The saved skins, which of them each account wears, and which one still has to
/// be sent to Minecraft. The last two go with the account and with the skin.
pub const MIGRATION: Migration = Migration {
    id: "skins.v1",
    sql: r#"
CREATE TABLE saved_skins (
    texture_key TEXT PRIMARY KEY NOT NULL
        CHECK (length(texture_key) = 64 AND texture_key NOT GLOB '*[^0-9a-f]*'),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    variant TEXT NOT NULL CHECK (variant IN ('classic', 'slim')),
    source TEXT NOT NULL CHECK (length(source) BETWEEN 1 AND 64),
    cape_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    byte_size INTEGER NOT NULL CHECK (byte_size BETWEEN 1 AND 262144),
    png BLOB NOT NULL CHECK (length(png) = byte_size)
);
CREATE TABLE worn_skins (
    account_id TEXT PRIMARY KEY NOT NULL REFERENCES accounts(account_id) ON DELETE CASCADE,
    texture_key TEXT NOT NULL REFERENCES saved_skins(texture_key) ON DELETE CASCADE,
    applied_at TEXT NOT NULL
);
CREATE INDEX worn_skins_texture ON worn_skins(texture_key);
CREATE TABLE chosen_skins (
    account_id TEXT PRIMARY KEY NOT NULL REFERENCES accounts(account_id) ON DELETE CASCADE,
    texture_key TEXT NOT NULL REFERENCES saved_skins(texture_key) ON DELETE CASCADE,
    before_url TEXT,
    before_variant TEXT NOT NULL CHECK (before_variant IN ('classic', 'slim')),
    before_cape TEXT
);
CREATE INDEX chosen_skins_texture ON chosen_skins(texture_key);
"#,
};

/// What an account wears at Minecraft.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Worn {
    pub url: Option<String>,
    pub variant: SkinVariant,
    pub cape: Option<String>,
}

/// A skin that Minecraft doesn't have yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Chosen {
    pub texture_key: String,
    /// What the account wore when it was chosen, as far as Axial knew.
    pub before: Worn,
}

pub(super) struct NewSkin<'a> {
    pub name: String,
    pub variant: SkinVariant,
    pub source: &'a str,
    pub cape_id: Option<String>,
}

impl<'a> NewSkin<'a> {
    /// A skin that is already saved keeps its name and source.
    fn known_as(self, saved: Option<&'a SavedSkinRecord>) -> Self {
        match saved {
            Some(saved) => NewSkin {
                name: saved.name.clone(),
                source: &saved.source,
                ..self
            },
            None => self,
        }
    }
}

#[derive(Clone)]
pub(super) struct SavedSkinStore {
    metadata: Arc<MetadataStore>,
}

impl SavedSkinStore {
    pub fn new(metadata: Arc<MetadataStore>) -> Self {
        Self { metadata }
    }

    /// The marks say what this account wears.
    pub fn list(
        &self,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<SavedSkinRecord>, SkinLibraryError> {
        self.metadata.read(|connection| {
            let mut statement = connection.prepare(
                "SELECT s.texture_key, s.name, s.variant, s.source, s.cape_id,
                 s.created_at, s.updated_at,
                 (SELECT applied_at FROM worn_skins w
                  WHERE w.texture_key = s.texture_key AND w.account_id = ?1),
                 s.byte_size
                 FROM saved_skins s ORDER BY s.updated_at DESC, s.name, s.texture_key LIMIT 32769",
            )?;
            let rows = statement.query_map([account_id.map(AccountId::as_str)], read_record)?;
            let mut records = Vec::new();
            let mut total = 0_u64;
            for row in rows {
                let record = row?;
                validate_record(&record)?;
                total = total
                    .checked_add(record.byte_size as u64)
                    .ok_or(SkinLibraryError::InvalidData)?;
                if records.len() == MAX_SAVED_SKINS || total > MAX_TOTAL_PNG_BYTES {
                    return Err(SkinLibraryError::InvalidData);
                }
                records.push(record);
            }
            Ok(records)
        })
    }

    pub fn get(&self, key: &str) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        self.metadata.read(|connection| get(connection, key))
    }

    /// The saved skin that shows the same picture.
    pub fn find(&self, png: &[u8]) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        self.metadata
            .read(|connection| get(connection, &saved_as(connection, png)?.0))
    }

    pub fn read_png(&self, key: &str) -> Result<Option<Vec<u8>>, SkinLibraryError> {
        self.metadata.read(|connection| read_png(connection, key))
    }

    /// Without a cape of its own, a skin that is already saved keeps the one it has.
    pub fn save(
        &self,
        mut skin: NewSkin<'_>,
        png: &[u8],
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let (key, png) = saved_as(transaction, png)?;
            let saved = get(transaction, &key)?;
            let cape = saved.as_ref().and_then(|saved| saved.cape_id.clone());
            skin.cape_id = skin.cape_id.or(cape);
            // Wearing a default skin saves it too, but that is not the player's own entry yet.
            let saved = saved.filter(|saved| saved.source != DEFAULT_SKIN_SOURCE);
            save(transaction, skin.known_as(saved.as_ref()), &key, &png)
        })
    }

    /// Saves what the account wears. A skin that still has to be sent keeps the
    /// model and cape to send.
    pub fn save_worn(
        &self,
        account_id: &AccountId,
        skin: NewSkin<'_>,
        png: &[u8],
    ) -> Result<SavedSkinRecord, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let (key, png) = saved_as(transaction, png)?;
            let saved = get(transaction, &key)?;
            let waits: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM chosen_skins WHERE texture_key = ?1)",
                [&key],
                |row| row.get(0),
            )?;
            if waits && let Some(saved) = saved {
                return Ok(saved);
            }
            save(transaction, skin.known_as(saved.as_ref()), &key, &png)?;
            wear(transaction, account_id, &key)?;
            require_record(transaction, &key)
        })
    }

    pub fn update_metadata(
        &self,
        key: &str,
        name: Option<String>,
        variant: Option<SkinVariant>,
        cape_id: Option<Option<String>>,
    ) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let Some(mut record) = get(transaction, key)? else {
                return Ok(None);
            };
            let before = (record.variant, record.cape_id.clone());
            record.name = name.unwrap_or(record.name);
            record.variant = variant.unwrap_or(record.variant);
            record.cape_id = cape_id.unwrap_or(record.cape_id);
            if before != (record.variant, record.cape_id.clone()) {
                worn_by_nobody(transaction, key)?;
            }
            record.updated_at = crate::timestamp::now();
            validate_record(&record)?;
            transaction.execute(
                "UPDATE saved_skins SET name = ?2, variant = ?3, cape_id = ?4, updated_at = ?5
                 WHERE texture_key = ?1",
                params![
                    key,
                    record.name,
                    record.variant.as_str(),
                    record.cape_id,
                    record.updated_at
                ],
            )?;
            get(transaction, key)
        })
    }

    pub fn replace_texture(
        &self,
        old_key: &str,
        name: Option<String>,
        variant: SkinVariant,
        cape_id: Option<Option<String>>,
        png: &[u8],
    ) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let Some(old) = get(transaction, old_key)? else {
                return Ok(None);
            };
            let (new_key, png) = saved_as(transaction, png)?;
            let existing = get(transaction, &new_key)?;
            let cape_id = cape_id.unwrap_or_else(|| old.cape_id.clone());
            let compatible_existing = existing
                .as_ref()
                .is_some_and(|existing| existing.variant == variant && existing.cape_id == cape_id);
            if !compatible_existing {
                worn_by_nobody(transaction, &new_key)?;
            }
            let record = SavedSkinRecord {
                texture_key: new_key.clone(),
                name: name.unwrap_or(old.name),
                variant,
                source: old.source,
                cape_id,
                created_at: old.created_at,
                updated_at: crate::timestamp::now(),
                applied_at: None,
                byte_size: png.len(),
            };
            write_record(transaction, &record, &png)?;
            if old_key != new_key {
                // Whoever chose the old picture gets the new one.
                transaction.execute(
                    "UPDATE chosen_skins SET texture_key = ?2 WHERE texture_key = ?1",
                    [old_key, &new_key],
                )?;
                delete_record(transaction, old_key)?;
            }
            enforce_capacity(transaction)?;
            get(transaction, &new_key)
        })
    }

    pub fn delete_unapplied(&self, key: &str) -> Result<SavedSkinDeleteResult, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let Some(record) = get(transaction, key)? else {
                return Ok(SavedSkinDeleteResult::Missing);
            };
            if record.applied_at.is_some() {
                return Ok(SavedSkinDeleteResult::Applied);
            }
            delete_record(transaction, key)?;
            Ok(SavedSkinDeleteResult::Deleted(record))
        })
    }

    /// Stores the choice, unless the skin is gone. A newer choice keeps what was
    /// worn before the older one, because nothing was sent since.
    pub fn choose(
        &self,
        account_id: &AccountId,
        key: &str,
        before: &Worn,
    ) -> Result<bool, SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            let chosen = transaction.execute(
                "INSERT INTO chosen_skins(account_id, texture_key, before_url, before_variant, before_cape)
                 SELECT ?1, texture_key, ?3, ?4, ?5 FROM saved_skins WHERE texture_key = ?2
                 ON CONFLICT(account_id) DO UPDATE SET texture_key = excluded.texture_key",
                params![
                    account_id.as_str(),
                    key,
                    before.url,
                    before.variant.as_str(),
                    before.cape
                ],
            )?;
            Ok(chosen == 1)
        })
    }

    pub fn chosen(&self, account_id: &AccountId) -> Result<Option<Chosen>, SkinLibraryError> {
        self.metadata.read(|connection| {
            Ok(connection
                .query_row(
                    "SELECT texture_key, before_url, before_variant, before_cape
                     FROM chosen_skins WHERE account_id = ?1",
                    [account_id.as_str()],
                    |row| {
                        Ok(Chosen {
                            texture_key: row.get(0)?,
                            before: Worn {
                                url: row.get(1)?,
                                variant: read_variant(row, 2)?,
                                cape: row.get(3)?,
                            },
                        })
                    },
                )
                .optional()?)
        })
    }

    /// The accounts whose choice still has to be sent.
    pub fn waiting(&self) -> Result<Vec<AccountId>, SkinLibraryError> {
        self.metadata.read(|connection| {
            connection
                .prepare("SELECT account_id FROM chosen_skins")?
                .query_and_then([], |row| {
                    AccountId::parse(&row.get::<_, String>(0)?)
                        .map_err(|_| SkinLibraryError::InvalidData)
                })?
                .collect()
        })
    }

    /// Whether this was the choice.
    pub fn unchoose(&self, account_id: &AccountId, key: &str) -> Result<bool, SkinLibraryError> {
        self.metadata
            .transaction(|transaction| unchoose(transaction, account_id, key))
    }

    /// Stores what the account wears now. A sent skin whose model or cape is
    /// another one by now is not worn and stays chosen, as does a newer choice.
    pub fn settle(
        &self,
        account_id: &AccountId,
        now: &Worn,
        sent: Option<&SavedSkinRecord>,
    ) -> Result<(), SkinLibraryError> {
        self.metadata.transaction(|transaction| {
            clear_worn(transaction, account_id)?;
            if let Some(sent) = sent
                && get(transaction, &sent.texture_key)?.is_some_and(|skin| {
                    skin.variant == sent.variant && skin.cape_id == sent.cape_id
                })
            {
                wear(transaction, account_id, &sent.texture_key)?;
                unchoose(transaction, account_id, &sent.texture_key)?;
            }
            transaction.execute(
                "UPDATE chosen_skins SET before_url = ?2, before_variant = ?3, before_cape = ?4
                 WHERE account_id = ?1",
                params![account_id.as_str(), now.url, now.variant.as_str(), now.cape],
            )?;
            Ok(())
        })
    }

    pub fn clear_worn(&self, account_id: &AccountId) -> Result<(), SkinLibraryError> {
        self.metadata
            .transaction(|transaction| clear_worn(transaction, account_id))
    }
}

/// With the newest mark of any account.
fn get(connection: &Connection, key: &str) -> Result<Option<SavedSkinRecord>, SkinLibraryError> {
    let record = connection
        .query_row(
            "SELECT s.texture_key, s.name, s.variant, s.source, s.cape_id, s.created_at, s.updated_at,
             (SELECT MAX(applied_at) FROM worn_skins w WHERE w.texture_key = s.texture_key),
             s.byte_size
             FROM saved_skins s WHERE texture_key = ?1",
            [key],
            read_record,
        )
        .optional()?;
    if let Some(record) = &record {
        validate_record(record)?;
    }
    Ok(record)
}

fn require_record(connection: &Connection, key: &str) -> Result<SavedSkinRecord, SkinLibraryError> {
    get(connection, key)?.ok_or(SkinLibraryError::InvalidData)
}

fn read_record(row: &Row<'_>) -> rusqlite::Result<SavedSkinRecord> {
    let size: i64 = row.get(8)?;
    if size <= 0 || size > SKIN_PNG_MAX_BYTES as i64 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(SavedSkinRecord {
        texture_key: row.get(0)?,
        name: row.get(1)?,
        variant: read_variant(row, 2)?,
        source: row.get(3)?,
        cape_id: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        applied_at: row.get(7)?,
        byte_size: size as usize,
    })
}

fn read_variant(row: &Row<'_>, column: usize) -> rusqlite::Result<SkinVariant> {
    match row.get_ref(column)?.as_str()? {
        "classic" => Ok(SkinVariant::Classic),
        "slim" => Ok(SkinVariant::Slim),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

fn read_png(connection: &Connection, key: &str) -> Result<Option<Vec<u8>>, SkinLibraryError> {
    let Some(record) = get(connection, key)? else {
        return Ok(None);
    };
    // Check SQLite's actual value length before copying the BLOB into Rust.
    let length: i64 = connection.query_row(
        "SELECT length(png) FROM saved_skins WHERE texture_key=?1",
        [key],
        |row| row.get(0),
    )?;
    if length != record.byte_size as i64 || length > SKIN_PNG_MAX_BYTES as i64 {
        return Err(SkinLibraryError::InvalidData);
    }
    let png: Vec<u8> = connection.query_row(
        "SELECT png FROM saved_skins WHERE texture_key=?1",
        [key],
        |row| row.get(0),
    )?;
    if texture_key(&png) != key {
        return Err(SkinLibraryError::InvalidData);
    }
    Ok(Some(png))
}

/// The key and bytes of a picture. One that is already saved keeps those it has:
/// another version of Axial can write the same picture with other bytes.
fn saved_as(connection: &Connection, png: &[u8]) -> Result<(String, Vec<u8>), SkinLibraryError> {
    let key = texture_key(png);
    if get(connection, &key)?.is_none() {
        let pixels = skin_pixels(png)?;
        let mut statement = connection.prepare("SELECT texture_key, png FROM saved_skins")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let saved: Vec<u8> = row.get(1)?;
            if skin_pixels(&saved).is_ok_and(|saved| saved == pixels) {
                return Ok((row.get(0)?, saved));
            }
        }
    }
    Ok((key, png.to_vec()))
}

fn save(
    transaction: &Transaction<'_>,
    skin: NewSkin<'_>,
    key: &str,
    png: &[u8],
) -> Result<SavedSkinRecord, SkinLibraryError> {
    let previous = get(transaction, key)?;
    let looks_the_same = previous.as_ref().is_some_and(|previous| {
        previous.variant == skin.variant && previous.cape_id == skin.cape_id
    });
    if !looks_the_same {
        worn_by_nobody(transaction, key)?;
    }
    let now = crate::timestamp::now();
    let record = SavedSkinRecord {
        texture_key: key.to_owned(),
        name: skin.name,
        variant: skin.variant,
        source: skin.source.to_owned(),
        cape_id: skin.cape_id,
        created_at: previous.map_or_else(|| now.clone(), |previous| previous.created_at),
        updated_at: now,
        applied_at: None,
        byte_size: png.len(),
    };
    write_record(transaction, &record, png)?;
    enforce_capacity(transaction)?;
    require_record(transaction, key)
}

fn delete_record(transaction: &Transaction<'_>, key: &str) -> Result<(), SkinLibraryError> {
    transaction.execute("DELETE FROM saved_skins WHERE texture_key=?1", [key])?;
    Ok(())
}

fn write_record(
    transaction: &Transaction<'_>,
    record: &SavedSkinRecord,
    png: &[u8],
) -> Result<(), SkinLibraryError> {
    validate_record(record)?;
    transaction.execute(
        "INSERT INTO saved_skins(texture_key,name,variant,source,cape_id,created_at,updated_at,byte_size,png)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(texture_key) DO UPDATE SET name=excluded.name,variant=excluded.variant,
         source=excluded.source,cape_id=excluded.cape_id,created_at=excluded.created_at,
         updated_at=excluded.updated_at,
         byte_size=excluded.byte_size,png=excluded.png",
        params![record.texture_key,record.name,record.variant.as_str(),record.source,record.cape_id,
            record.created_at,record.updated_at,record.byte_size as i64,png],
    )?;
    Ok(())
}

fn wear(
    transaction: &Transaction<'_>,
    account_id: &AccountId,
    key: &str,
) -> Result<(), SkinLibraryError> {
    transaction.execute(
        "INSERT INTO worn_skins(account_id, texture_key, applied_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id) DO UPDATE SET
         texture_key = excluded.texture_key, applied_at = excluded.applied_at",
        params![account_id.as_str(), key, crate::timestamp::now()],
    )?;
    Ok(())
}

fn clear_worn(
    transaction: &Transaction<'_>,
    account_id: &AccountId,
) -> Result<(), SkinLibraryError> {
    transaction.execute(
        "DELETE FROM worn_skins WHERE account_id = ?1",
        [account_id.as_str()],
    )?;
    Ok(())
}

fn worn_by_nobody(transaction: &Transaction<'_>, key: &str) -> Result<(), SkinLibraryError> {
    transaction.execute("DELETE FROM worn_skins WHERE texture_key=?1", [key])?;
    Ok(())
}

fn unchoose(
    transaction: &Transaction<'_>,
    account_id: &AccountId,
    key: &str,
) -> Result<bool, SkinLibraryError> {
    let forgotten = transaction.execute(
        "DELETE FROM chosen_skins WHERE account_id = ?1 AND texture_key = ?2",
        [account_id.as_str(), key],
    )?;
    Ok(forgotten == 1)
}

fn enforce_capacity(transaction: &Transaction<'_>) -> Result<(), SkinLibraryError> {
    let (count, total): (i64, i64) = transaction.query_row(
        "SELECT COUNT(*),COALESCE(SUM(byte_size),0) FROM saved_skins",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if count > MAX_SAVED_SKINS as i64 || total > MAX_TOTAL_PNG_BYTES as i64 {
        return Err(SkinLibraryError::Capacity);
    }
    Ok(())
}

fn validate_record(record: &SavedSkinRecord) -> Result<(), SkinLibraryError> {
    let valid = validate_texture_key(&record.texture_key)
        .is_ok_and(|value| value == record.texture_key)
        && validate_name(&record.name).is_ok_and(|value| value == record.name)
        && !record.source.is_empty()
        && record.source.len() <= 64
        && portable_token(&record.source)
        && record
            .cape_id
            .as_ref()
            .is_none_or(|id| validate_cape_id(id).is_ok_and(|value| value == *id))
        && record.byte_size > 0
        && record.byte_size <= SKIN_PNG_MAX_BYTES;
    if !valid {
        return Err(SkinLibraryError::InvalidData);
    }
    for timestamp in [
        Some(&record.created_at),
        Some(&record.updated_at),
        record.applied_at.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if timestamp.len() > 64 || crate::timestamp::parse(timestamp).is_none() {
            return Err(SkinLibraryError::InvalidData);
        }
    }
    Ok(())
}

impl From<rusqlite::Error> for SkinLibraryError {
    fn from(error: rusqlite::Error) -> Self {
        StorageError::from(error).into()
    }
}

impl From<StorageError> for SkinLibraryError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Corrupt
            | StorageError::Sqlite(
                rusqlite::Error::InvalidQuery
                | rusqlite::Error::InvalidColumnType(..)
                | rusqlite::Error::IntegralValueOutOfRange(..)
                | rusqlite::Error::FromSqlConversionFailure(..),
            ) => Self::InvalidData,
            StorageError::Busy | StorageError::Closed | StorageError::BudgetExceeded => {
                Self::Conflict
            }
            error => Self::Files(error.trouble()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::directory::AccountDirectory;
    use crate::testing::Fixture;

    fn alice() -> AccountId {
        AccountId::offline("Alice")
    }
    fn bob() -> AccountId {
        AccountId::offline("Bob")
    }

    fn worn(url: &str) -> Worn {
        Worn {
            url: Some(url.into()),
            variant: SkinVariant::Classic,
            cape: None,
        }
    }

    fn mark_worn(store: &SavedSkinStore, account: &AccountId, key: &str) {
        let skin = store.get(key).unwrap().unwrap();
        store.settle(account, &worn("now"), Some(&skin)).unwrap();
    }

    fn accounts(metadata: Arc<MetadataStore>) {
        let accounts = AccountDirectory::new(metadata).unwrap();
        accounts.add_offline("Alice").unwrap();
        accounts.add_offline("Bob").unwrap();
    }

    fn png(red: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 64, 64);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[red, 20, 30, 255].repeat(64 * 64))
                .unwrap();
        }
        crate::media::normalize_skin_png(&bytes).unwrap().png_bytes
    }

    fn store() -> (Arc<MetadataStore>, SavedSkinStore) {
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        accounts(metadata.clone());
        metadata.migrate(&[MIGRATION]).unwrap();
        (metadata.clone(), SavedSkinStore::new(metadata))
    }

    fn save(store: &SavedSkinStore, bytes: &[u8], name: &str) -> SavedSkinRecord {
        let skin = NewSkin {
            name: name.into(),
            variant: SkinVariant::Classic,
            source: "local_upload",
            cape_id: None,
        };
        store.save(skin, bytes).unwrap()
    }

    #[test]
    fn png_and_metadata_survive_reopen_with_exact_content_identity() {
        let fixture = Fixture::new();
        accounts(fixture.storage.clone());
        let bytes = png(11);
        let (key, applied_at) = {
            let store = SavedSkinStore::new(fixture.storage.clone());
            let key = save(&store, &bytes, "A retained skin").texture_key;
            save(&store, &bytes, "Saved again without a duplicate");
            mark_worn(&store, &alice(), &key);
            let applied_at = store.get(&key).unwrap().unwrap().applied_at;
            (key, applied_at)
        };
        let fixture = Fixture::builder().reopen(fixture);
        let reopened = SavedSkinStore::new(fixture.storage.clone());
        assert!(applied_at.is_some());
        let records = reopened.list(Some(&alice())).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].name, "A retained skin");
        assert_eq!(records[0].applied_at, applied_at);
        assert_eq!(reopened.read_png(&key).unwrap().unwrap(), bytes);
    }

    #[test]
    fn the_same_picture_in_other_bytes_is_the_same_skin() {
        let (_, store) = store();
        let ours = png(11);
        let mut theirs = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut theirs, 64, 64);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[11, 20, 30].repeat(64 * 64))
                .unwrap();
        }
        let first = save(&store, &theirs, "First");
        let key = &first.texture_key;
        mark_worn(&store, &alice(), key);
        assert_eq!(&save(&store, &ours, "Again").texture_key, key);
        assert_eq!(&store.find(&ours).unwrap().unwrap().texture_key, key);
        let replaced = store
            .replace_texture(key, None, SkinVariant::Classic, None, &ours)
            .unwrap()
            .unwrap();
        assert_eq!(&replaced.texture_key, key);
        assert!(replaced.applied_at.is_some());
        assert_eq!(store.list(None).unwrap().len(), 1);
        assert_eq!(store.read_png(key).unwrap().unwrap(), theirs);
        assert!(store.find(&png(22)).unwrap().is_none());
    }

    #[test]
    fn a_worn_skin_belongs_to_its_account_and_cannot_be_deleted() {
        let (_, store) = store();
        let first = save(&store, &png(11), "First").texture_key;
        let other = save(&store, &png(22), "Other").texture_key;
        mark_worn(&store, &alice(), &first);
        mark_worn(&store, &bob(), &other);
        let worn_at = store.get(&first).unwrap().unwrap().applied_at;
        let renamed = store
            .update_metadata(&first, Some("Renamed".into()), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(renamed.applied_at, worn_at);
        assert!(matches!(
            store.delete_unapplied(&first).unwrap(),
            SavedSkinDeleteResult::Applied
        ));
        store.clear_worn(&alice()).unwrap();
        assert!(matches!(
            store.delete_unapplied(&first).unwrap(),
            SavedSkinDeleteResult::Deleted(_)
        ));
        assert!(store.list(Some(&bob())).unwrap()[0].applied_at.is_some());
        assert!(store.list(Some(&alice())).unwrap()[0].applied_at.is_none());
        assert!(store.list(None).unwrap()[0].applied_at.is_none());
    }

    #[test]
    fn a_choice_follows_its_skin_and_goes_with_it() {
        let (_, store) = store();
        let first = save(&store, &png(11), "First").texture_key;
        let second = save(&store, &png(22), "Second").texture_key;
        assert!(
            !store
                .choose(&alice(), &"0".repeat(64), &worn("old"))
                .unwrap()
        );
        assert!(store.choose(&alice(), &first, &worn("old")).unwrap());
        assert!(store.choose(&bob(), &second, &worn("bob")).unwrap());

        // Replaced by a picture that is saved already.
        store
            .replace_texture(&first, None, SkinVariant::Classic, None, &png(22))
            .unwrap();
        for account in [alice(), bob()] {
            assert_eq!(store.chosen(&account).unwrap().unwrap().texture_key, second);
        }

        let third = save(&store, &png(33), "Third").texture_key;
        store.choose(&alice(), &third, &worn("new")).unwrap();
        let newer = store.chosen(&alice()).unwrap().unwrap();
        assert_eq!((newer.texture_key, newer.before), (third, worn("old")));

        store.delete_unapplied(&second).unwrap();
        assert!(store.chosen(&bob()).unwrap().is_none());
        assert_eq!(store.waiting().unwrap(), [alice()]);
    }

    #[test]
    fn a_skin_is_only_worn_as_it_was_sent() {
        let (_, store) = store();
        let first = save(&store, &png(11), "First");
        let key = &first.texture_key;
        store.choose(&alice(), key, &worn("old")).unwrap();
        let slim = Some(SkinVariant::Slim);
        let edited = store
            .update_metadata(key, None, slim, None)
            .unwrap()
            .unwrap();
        store.settle(&alice(), &worn("new"), Some(&first)).unwrap();
        assert!(store.list(Some(&alice())).unwrap()[0].applied_at.is_none());
        assert_eq!(store.chosen(&alice()).unwrap().unwrap().before, worn("new"));
        store.settle(&alice(), &worn("new"), Some(&edited)).unwrap();
        assert!(store.list(Some(&alice())).unwrap()[0].applied_at.is_some());
        assert!(store.chosen(&alice()).unwrap().is_none());
    }

    #[test]
    fn failed_replacement_rolls_back_bytes_records_and_account_markers() {
        let (metadata, store) = store();
        let bytes = png(11);
        let original = save(&store, &bytes, "Original");
        mark_worn(&store, &alice(), &original.texture_key);
        metadata.transaction(|transaction| -> Result<(), StorageError> {
            transaction.execute_batch("CREATE TRIGGER reject_skin_replacement BEFORE DELETE ON saved_skins BEGIN SELECT RAISE(ABORT, 'injected replacement failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            store
                .replace_texture(
                    &original.texture_key,
                    None,
                    SkinVariant::Slim,
                    None,
                    &png(22)
                )
                .is_err()
        );
        let records = store.list(Some(&alice())).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].texture_key, original.texture_key);
        assert!(records[0].applied_at.is_some());
        assert_eq!(
            store.read_png(&original.texture_key).unwrap().unwrap(),
            bytes
        );
    }

    #[test]
    fn corrupt_or_wrong_content_address_is_never_delivered() {
        let (metadata, store) = store();
        let first = save(&store, &png(11), "Original");
        let wrong = png(22);
        metadata
            .transaction(|transaction| -> Result<(), StorageError> {
                transaction.execute(
                    "UPDATE saved_skins SET png=?1,byte_size=?2 WHERE texture_key=?3",
                    params![wrong, wrong.len() as i64, first.texture_key],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store.read_png(&first.texture_key),
            Err(SkinLibraryError::InvalidData)
        );
    }

    #[test]
    fn account_removal_cascades_its_marker_without_clearing_another_account() {
        let (metadata, store) = store();
        let skin = save(&store, &png(11), "Shared texture");
        mark_worn(&store, &alice(), &skin.texture_key);
        mark_worn(&store, &bob(), &skin.texture_key);
        let directory = AccountDirectory::new(metadata).unwrap();
        directory.remove(&AccountId::offline("Alice")).unwrap();
        assert!(store.list(Some(&alice())).unwrap()[0].applied_at.is_none());
        assert!(store.list(Some(&bob())).unwrap()[0].applied_at.is_some());
        assert!(matches!(
            store.delete_unapplied(&skin.texture_key).unwrap(),
            SavedSkinDeleteResult::Applied
        ));
        directory.remove(&AccountId::offline("Bob")).unwrap();
        assert!(matches!(
            store.delete_unapplied(&skin.texture_key).unwrap(),
            SavedSkinDeleteResult::Deleted(_)
        ));
    }
}
