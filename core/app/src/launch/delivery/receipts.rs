//! What is known about each exact set of inputs, and which instance uses it.
//! The store holds the digest of a receipt. A file in the library never
//! vouches for itself.

use super::super::compiler::{self, Output};
use crate::{
    instances::model::InstanceId,
    storage::{MetadataStore, Migration, StorageError, rusqlite::OptionalExtension},
};
use axial_minecraft::managed_path::{ManagedLibraryFile, ManagedLibraryOperation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io, sync::Arc};

const MAX_RECEIPT: u64 = 4 << 20;

pub(crate) const MIGRATION: Migration = Migration {
    id: "runtime_receipts.v1",
    sql: "CREATE TABLE runtime_receipts (
        inputs BLOB NOT NULL UNIQUE CHECK(length(inputs)=32),
        receipt BLOB NOT NULL CHECK(length(receipt)=32)
    ) STRICT;",
};

pub(crate) const USES: Migration = Migration {
    id: "runtime_uses.v1",
    sql: "CREATE TABLE runtime_uses (
        instance TEXT NOT NULL UNIQUE,
        inputs BLOB NOT NULL CHECK(length(inputs)=32)
    ) STRICT;",
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Answer {
    No,
    Yes,
    /// The digest of the receipt of a finished delivery.
    Receipt([u8; 32]),
}

const NO: [u8; 32] = [0; 32];
const YES: [u8; 32] = [1; 32];

/// The place of the answer for one exact set of inputs.
#[derive(Clone)]
pub(in super::super) struct Slot {
    storage: Arc<MetadataStore>,
    inputs: [u8; 32],
}

impl Slot {
    pub(in super::super) fn new(storage: &Arc<MetadataStore>, inputs: [u8; 32]) -> Self {
        Self {
            storage: storage.clone(),
            inputs,
        }
    }

    #[cfg(test)]
    pub(super) fn storage(&self) -> &Arc<MetadataStore> {
        &self.storage
    }

    pub(super) fn inputs(&self) -> [u8; 32] {
        self.inputs
    }

    pub(in super::super) fn get(&self) -> io::Result<Option<Answer>> {
        let stored = self.storage.read::<_, StorageError>(|db| {
            Ok(db
                .query_row(
                    "SELECT receipt FROM runtime_receipts WHERE inputs=?1",
                    [self.inputs.as_slice()],
                    |row| row.get(0),
                )
                .optional()?)
        });
        Ok(stored
            .map_err(io::Error::other)?
            .map(|stored| match stored {
                NO => Answer::No,
                YES => Answer::Yes,
                receipt => Answer::Receipt(receipt),
            }))
    }

    pub(in super::super) fn put(&self, answer: Answer) -> io::Result<()> {
        let stored = match answer {
            Answer::No => NO,
            Answer::Yes => YES,
            Answer::Receipt(receipt) => receipt,
        };
        self.storage
            .transaction::<_, StorageError>(|tx| {
                if tx.execute(
                    "INSERT OR REPLACE INTO runtime_receipts(inputs,receipt) VALUES (?1,?2)",
                    (self.inputs.as_slice(), stored.as_slice()),
                )? != 1
                {
                    return Err(StorageError::Corrupt);
                }
                tx.execute(
                    "DELETE FROM runtime_receipts WHERE rowid NOT IN (
                         SELECT rowid FROM runtime_receipts ORDER BY rowid DESC LIMIT 128
                     )",
                    [],
                )?;
                Ok(())
            })
            .map_err(io::Error::other)
    }

    /// This instance now uses this answer, instead of the one that it had
    /// before its mods changed.
    pub(super) fn claim(&self, instance: &InstanceId) -> io::Result<()> {
        self.storage
            .execute(
                "INSERT OR REPLACE INTO runtime_uses(instance,inputs) VALUES (?1,?2)",
                (instance.to_string(), self.inputs.as_slice()),
            )
            .map(drop)
            .map_err(io::Error::other)
    }
}

/// A deleted instance uses nothing.
pub(in super::super) fn forget(storage: &MetadataStore, instance: &InstanceId) -> io::Result<()> {
    storage
        .execute(
            "DELETE FROM runtime_uses WHERE instance=?1",
            [instance.to_string()],
        )
        .map(drop)
        .map_err(io::Error::other)
}

/// Drops the receipts that no instance claimed. Called once the instances that
/// a player returns to had their turn. Any other one is prepared again.
pub(in super::super) fn forget_unclaimed(storage: &MetadataStore) -> io::Result<()> {
    storage
        .execute(
            "DELETE FROM runtime_receipts WHERE receipt NOT IN (?1,?2)
         AND inputs NOT IN (SELECT inputs FROM runtime_uses)",
            [NO.as_slice(), YES.as_slice()],
        )
        .map(drop)
        .map_err(io::Error::other)
}

/// The names of all files that this compiler and its stored receipts need.
pub(in super::super) fn needed(
    storage: &MetadataStore,
    op: &ManagedLibraryOperation,
    compiler: &str,
) -> io::Result<BTreeSet<String>> {
    let stored = storage
        .read::<_, StorageError>(|db| {
            let mut query = db.prepare("SELECT DISTINCT receipt FROM runtime_receipts")?;
            Ok(query
                .query_map([], |row| row.get::<_, [u8; 32]>(0))?
                .collect::<Result<Vec<_>, _>>()?)
        })
        .map_err(io::Error::other)?;
    let mut names = BTreeSet::from([format!("{compiler}.jar")]);
    for digest in stored
        .into_iter()
        .filter(|stored| ![NO, YES].contains(stored))
    {
        // Nothing can use a damaged receipt or that of another compiler.
        if let Some(receipt) = Receipt::read(op, digest)?
            && receipt.compiler == compiler
        {
            names.extend([Receipt::name(digest), receipt.artifact.name("jar")]);
        }
    }
    Ok(names)
}

/// One finished delivery and the files that it was made from.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) compiler: String,
    pub(super) artifact: Output,
    /// The revision of every input, in the order of its path.
    pub(super) inputs: Vec<String>,
}

impl Receipt {
    fn name(digest: [u8; 32]) -> String {
        format!("{}.json", hex::encode(digest))
    }

    pub(super) fn read(op: &ManagedLibraryOperation, digest: [u8; 32]) -> io::Result<Option<Self>> {
        let Some(file) = compiler::open(op, &Self::name(digest))? else {
            return Ok(None);
        };
        let bytes = file.read_bounded(MAX_RECEIPT)?;
        Ok((Sha256::digest(&bytes)[..] == digest)
            .then(|| serde_json::from_slice(&bytes).ok())
            .flatten())
    }

    /// Publishes the archive first, so that no receipt names a missing one.
    pub(super) fn publish(
        op: &ManagedLibraryOperation,
        compiler: &str,
        jar: &[u8],
        inputs: Vec<String>,
    ) -> io::Result<[u8; 32]> {
        let (sha256, artifact): (_, ManagedLibraryFile) = op.publish_compiled(jar, "jar")?;
        let receipt = Self {
            compiler: compiler.into(),
            artifact: Output::of(hex::encode(sha256), &artifact)?,
            inputs,
        };
        let (digest, _) = op.publish_compiled(&serde_json::to_vec(&receipt)?, "json")?;
        Ok(digest)
    }
}
