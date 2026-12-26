//! The launches that are linked, and the files that belong to them.

use super::{Launch, prepare::Dump, refused, settings::Settings, translated::Translated};
use crate::{
    files::ScopedDirectory,
    launch::{
        compiler::{self, Output},
        delivery, start,
        tool::Stop,
    },
    storage::{
        MetadataStore, StorageError,
        rusqlite::{OptionalExtension, Params},
    },
};
use axial_minecraft::managed_path::{ManagedLibraryFile, ManagedLibraryOperation};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::Arc,
    time::SystemTime,
};

pub(super) const REFUSED: i64 = i64::MAX;
/// All tables and images together. The launches played last keep theirs.
pub(super) const BUDGET: u64 = 8 << 30;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Image {
    Pending,
    /// This VM cannot use one.
    Absent,
    /// Launches with equal inputs share one image.
    Ready {
        inputs: String,
        /// Each one lies on top of the one before.
        outputs: Vec<Output>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Classes {
    /// The mods that were there.
    pub(super) mods: BTreeMap<String, String>,
    pub(super) translated: Translated,
    pub(super) loaders: Vec<Output>,
    pub(super) table: Output,
    pub(super) settings: Settings,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    /// Another compiler never uses this record.
    pub(super) compiler: String,
    /// The launch, whatever its mods are.
    pub(super) launch: [u8; 32],
    pub(super) classes: Option<Classes>,
    pub(super) image: Image,
}

impl Record {
    pub(super) fn outputs(&self) -> impl Iterator<Item = (&Output, &'static str)> {
        let images = match &self.image {
            Image::Ready { outputs, .. } => outputs.as_slice(),
            Image::Pending | Image::Absent => &[],
        };
        self.classes
            .iter()
            .flat_map(|classes| {
                let loaders = classes.loaders.iter().map(|loader| (loader, "jar"));
                loaders.chain([(&classes.table, "tab")])
            })
            .chain(images.iter().map(|image| (image, "jsa")))
    }

    /// The image, unless one of its archives was replaced since.
    pub(super) fn image(&self, launch: &Launch, library: &Path) -> Option<&[Output]> {
        let Image::Ready { inputs, outputs } = &self.image else {
            return None;
        };
        let dump = Dump::of(launch, self.classes.as_ref(), library).ok()?;
        (dump.inputs == *inputs).then_some(outputs)
    }

    /// Whether the settings and the translated mods still are what its classes were made with.
    pub(super) fn holds(&self, game: &ScopedDirectory) -> bool {
        self.classes.as_ref().is_none_or(|classes| {
            classes.settings.hold(game)
                && Translated::of(game).is_ok_and(|now| now == classes.translated)
        })
    }

    pub(super) fn open(&self, op: &ManagedLibraryOperation) -> io::Result<Vec<ManagedLibraryFile>> {
        self.outputs()
            .map(|(output, extension)| output.open(op, extension))
            .collect()
    }
}

#[derive(Clone)]
pub(super) struct Store {
    pub(super) db: Arc<MetadataStore>,
    /// The instance whose launch this is. Equal instances share one record.
    pub(super) instance: String,
}

impl Store {
    pub(super) fn get(&self, inputs: &[u8; 32]) -> Option<(i64, Option<Record>)> {
        let (failures, record) = self
            .db
            .read::<_, StorageError>(|db| {
                Ok(db
                    .query_row(
                        "SELECT failures, record FROM linked_launches WHERE inputs=?1",
                        [inputs.as_slice()],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
                    )
                    .optional()?)
            })
            .ok()??;
        let record = record.and_then(|record| serde_json::from_str(&record).ok());
        Some((failures, record))
    }

    /// A finished record replaces what this instance had before its mods changed.
    /// Of a launch that failed only the failure stays.
    pub(super) fn put(
        &self,
        inputs: &[u8; 32],
        failures: i64,
        record: Option<&Record>,
    ) -> io::Result<()> {
        let json = record.map(serde_json::to_string).transpose()?;
        self.write(
            "INSERT OR REPLACE INTO linked_launches(inputs,instance,failures,record,used)
             VALUES (?1,?2,?3,?4,?5)",
            (inputs.as_slice(), &self.instance, failures, json, now()),
        )?;
        if record.is_some() {
            for sql in [
                "UPDATE linked_launches SET record=NULL
                 WHERE instance=?1 AND inputs<>?2 AND failures=?3",
                "DELETE FROM linked_launches
                 WHERE instance=?1 AND inputs<>?2 AND failures<>?3 AND record IS NOT NULL",
            ] {
                self.db
                    .execute(sql, (&self.instance, inputs.as_slice(), REFUSED))
                    .map_err(io::Error::other)?;
            }
        }
        Ok(())
    }

    /// The launch never uses its record again. A search for the reason of its failure still can.
    pub(super) fn refuse(&self, inputs: &[u8; 32]) -> io::Result<()> {
        self.write(
            "INSERT INTO linked_launches(inputs,instance,failures,record,used)
             VALUES (?1,?2,?3,NULL,?4)
             ON CONFLICT(inputs) DO UPDATE SET failures=excluded.failures",
            (inputs.as_slice(), &self.instance, REFUSED, now()),
        )
    }

    pub(super) fn touch(&self, inputs: &[u8; 32]) -> io::Result<()> {
        self.write(
            "UPDATE linked_launches SET used=?2, instance=?3 WHERE inputs=?1",
            (inputs.as_slice(), now(), &self.instance),
        )
    }

    fn write(&self, sql: &str, values: impl Params) -> io::Result<()> {
        (self.db.execute(sql, values).map_err(io::Error::other)? == 1)
            .then_some(())
            .ok_or_else(refused)
    }

    /// What this instance holds now. A change to its mods or settings gives most of it back.
    pub(super) fn own_bytes(&self) -> io::Result<u64> {
        let records = self
            .db
            .read::<_, StorageError>(|db| {
                let mut query = db.prepare(
                    "SELECT record FROM linked_launches
                     WHERE instance=?1 AND record IS NOT NULL",
                )?;
                Ok(query
                    .query_map([&self.instance], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?)
            })
            .map_err(|_| refused())?;
        let records = records
            .iter()
            .filter_map(|record| serde_json::from_str::<Record>(record).ok());
        Ok(records
            .map(|record| record.outputs().map(|(output, _)| output.size).sum::<u64>())
            .sum())
    }

    /// The most recently used launches first, without records that nothing can use.
    pub(super) fn all(&self) -> io::Result<Vec<([u8; 32], Option<Record>)>> {
        let rows = self
            .db
            .read::<_, StorageError>(|db| {
                let mut query = db.prepare(
                    "SELECT inputs, record FROM linked_launches WHERE record IS NOT NULL
                     ORDER BY used DESC, rowid DESC LIMIT 256",
                )?;
                Ok(query
                    .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?)
            })
            .map_err(|_| refused())?;
        Ok(rows
            .into_iter()
            .map(|(inputs, record)| {
                let record = serde_json::from_str(&record).ok();
                let current = compiler::digest();
                (
                    inputs,
                    record.filter(|record: &Record| record.compiler == current),
                )
            })
            .collect())
    }

    /// Forgets the launches that no longer fit, then removes every published
    /// file that no launch, receipt or running game uses. Only the one owner of
    /// this work calls it, so nothing here is half published. It gives way to
    /// Play like the rest of that work.
    pub(super) fn sweep(&self, op: &ManagedLibraryOperation, stop: &Stop) -> io::Result<()> {
        let mut kept = BTreeSet::from([start::name().to_owned()]);
        let (mut bytes, mut full) = (0, false);
        for (inputs, record) in self.all()? {
            let added: Vec<_> = record
                .iter()
                .flat_map(Record::outputs)
                .map(|(output, extension)| (output.name(extension), output.size))
                .filter(|(name, _)| !kept.contains(name))
                .collect();
            let size: u64 = added.iter().map(|(_, size)| size).sum();
            full |= bytes > 0 && bytes + size > BUDGET;
            if full || record.is_none() {
                self.write(
                    "DELETE FROM linked_launches WHERE inputs=?1",
                    [inputs.as_slice()],
                )?;
            } else {
                bytes += size;
                kept.extend(added.into_iter().map(|(name, _)| name));
            }
        }
        self.db
            .execute(
                "DELETE FROM linked_launches WHERE rowid NOT IN (
                 SELECT rowid FROM linked_launches ORDER BY used DESC LIMIT 256
             )",
                [],
            )
            .map_err(io::Error::other)?;
        kept.extend(delivery::needed(&self.db, op, compiler::digest())?);
        op.sweep_published(|name| kept.contains(name) || stop())
    }
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}
