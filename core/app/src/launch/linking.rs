//! Linked launches. Ahead of Play, a loader gives every class to its own
//! transformers once and the results go into one table. A class image then lets
//! the VM map those classes instead of parsing them. Both serve only the exact
//! launch that they were made for. Any other launch runs as if they did not exist.

mod arguments;
mod prepare;
mod records;
mod settings;
mod translated;

use super::{
    compiler::{self, java_path},
    delivery::{self, Execution, planned},
    model::ValidatedLaunchCommand,
    mods::ModSet,
    tool::Stop,
};
use crate::{
    files::ScopedDirectory,
    instances::model::InstanceId,
    storage::{MetadataStore, Migration, StorageError},
};
use arguments::{SHARED_LIBRARIES, archives, arguments, layout, loader, replace, starter};
use axial_minecraft::{
    launch::PATH_SEPARATOR,
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation, PublishedUse},
};
pub(super) use prepare::{LOADER_CACHES, Preparation, folder, has_other_java};
use records::{Record, Store};
use sha2::Digest;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
pub(super) use translated::{translations, waits_for_start};

pub(crate) const MIGRATION: Migration = Migration {
    id: "linked_launches.v1",
    sql: "CREATE TABLE linked_launches (
        inputs BLOB NOT NULL UNIQUE CHECK(length(inputs)=32),
        instance TEXT NOT NULL,
        failures INTEGER NOT NULL CHECK(failures>=0),
        record TEXT,
        used INTEGER NOT NULL
    ) STRICT;",
};

/// The last Java whose diagnostic options were checked.
pub(super) const LAST_KNOWN_JAVA: u32 = 25;
/// How much class data Java holds outside the image before it collects some.
/// With an image that is so little that a game reaches the usual limit only in
/// the world, where the collection shows as a stutter. The limit takes no memory.
const METADATA_LIMIT: &str = "-XX:MetaspaceSize=";
/// How full the heap gets before Java 17 looks for garbage beside the game. Usually it learns that
/// while loading, from the rounds that class data causes, and then waits far longer than the 45 % it
/// begins with. With an image there are no such rounds, and it would learn in the world instead.
/// Later versions of Java learn a low value either way.
const MARKING_START: &str = "-XX:InitiatingHeapOccupancyPercent=60";

fn refused() -> io::Error {
    io::Error::other("the launch cannot be linked")
}

/// One exact launch, without its account, memory and window.
struct Launch {
    program: PathBuf,
    java: u32,
    main: String,
    args: Vec<String>,
    folders: Vec<String>,
    /// The archive that loads the classes, and the one that starts it.
    loaders: Vec<String>,
    shares_libraries: bool,
    layout: Vec<String>,
    arguments: [u8; 32],
    /// Names it without its mods.
    base: [u8; 32],
    inputs: [u8; 32],
}

impl Launch {
    /// Nothing for a launch that neither product exists for.
    fn of(command: &ValidatedLaunchCommand, mods: Option<&ModSet>) -> io::Result<Option<Self>> {
        let Execution { args, .. } = planned(command.delivery.as_ref(), &command.args);
        let java = command.runtime.info().major;
        let program = command.program().to_owned();
        let version = command.installed.version();
        let main = version.main_class.clone();
        let natives = command.prepared_natives.as_ref();
        let folders = std::iter::once(command.cwd.as_path())
            .chain(natives.map(|natives| natives.path()))
            .map(java_path)
            .collect::<io::Result<Vec<_>>>()?;
        let libraries = java_path(&command.library_dir.join("libraries"))?;
        let jvm = args.iter().position(|arg| *arg == main);
        let jvm = jvm.ok_or_else(refused)?;
        let archives = archives(&args[..jvm]);
        let loader = match mods {
            Some(_) => loader(&archives, &libraries)?,
            None => None,
        };
        if loader.is_none() && java < 17 {
            return Ok(None);
        }
        let shares_libraries = loader
            .as_ref()
            .is_some_and(|(kind, _)| *kind == SHARED_LIBRARIES);
        let starter = loader.as_ref().and_then(|_| starter(&archives, &libraries));
        let loaders = loader.map(|(_, path)| path).into_iter().chain(starter);
        let arguments = arguments(&args, &main, &folders);
        let mut inputs = compiler::key("linked launch", &command.installed, None);
        inputs.update(program.as_os_str().as_encoded_bytes());
        inputs.update([0]);
        inputs.update(arguments);
        let layout = layout(&args[..jvm]);
        for option in &layout {
            inputs.update(option);
            inputs.update([0]);
        }
        let base = inputs.clone().finalize().into();
        inputs.update(mods.map_or([0; 32], ModSet::digest));
        Ok(Some(Self {
            program,
            java,
            main,
            args: args.into_owned(),
            folders,
            loaders: loaders.collect(),
            shares_libraries,
            layout,
            arguments,
            base,
            inputs: inputs.finalize().into(),
        }))
    }
}

/// A launch that can read its classes from the table and the image.
pub(crate) struct Linked {
    store: Store,
    inputs: [u8; 32],
    main: String,
    folders: Vec<String>,
    arguments: [u8; 32],
    /// Every archive that has a patched one, and that one.
    loaders: Vec<(String, String)>,
    properties: Vec<String>,
    /// The table holds the classes as exactly these mods changed them.
    mods: Option<ModSet>,
    files: Vec<ManagedLibraryFile>,
    paths: Vec<PathBuf>,
    /// The game reads these files for as long as it runs.
    _published: PublishedUse,
}

/// What was prepared for a launch, or an error if nobody tries that again until its inputs change.
pub(super) async fn lookup(
    storage: &Arc<MetadataStore>,
    instance: &InstanceId,
    command: &ValidatedLaunchCommand,
    mods: Option<&ModSet>,
    game: &ScopedDirectory,
) -> io::Result<Option<Linked>> {
    let Ok(Some(launch)) = Launch::of(command, mods) else {
        return Ok(None);
    };
    let store = Store {
        db: storage.clone(),
        instance: instance.to_string(),
    };
    let op = command.library_operation.clone();
    let library = command.library_dir.clone();
    let game = game.clone();
    let mods = mods.cloned();
    let find = move || {
        let (failures, record) = store.get(&launch.inputs).unwrap_or_default();
        if prepare::is_over(failures, record.as_ref()) {
            return Err(refused());
        }
        let record = record.filter(|record| record.holds(&game));
        Ok(record.and_then(|record| Linked::of(&record, store, launch, mods, &op, &library)))
    };
    tokio::task::spawn_blocking(find).await.unwrap_or(Ok(None))
}

/// The classes of another launch, for a private copy of a game that has nearly the same mods.
pub(super) struct Lent {
    pub(super) linked: Linked,
    /// The mods that both have. Every other one of this game has to be named to the table.
    pub(super) mods: BTreeSet<String>,
    /// The other launch had mods that are not here.
    pub(super) lacks_some: bool,
}

/// Finds the launch that has most of these mods.
pub(super) async fn lend(
    storage: &Arc<MetadataStore>,
    instance: &InstanceId,
    command: &ValidatedLaunchCommand,
    mods: &ModSet,
) -> Option<Lent> {
    let launch = Launch::of(command, Some(mods)).ok()??;
    let store = Store {
        db: storage.clone(),
        instance: instance.to_string(),
    };
    let op = command.library_operation.clone();
    let library = command.library_dir.clone();
    let mods = mods.files().clone();
    let find = move || {
        let shared = |record: Record| {
            let classes = record.classes.as_ref()?;
            // With other mods, more of them can be translated anew.
            if !classes.translated.is_empty() {
                return None;
            }
            let then = &classes.mods;
            let shared = then
                .iter()
                .filter(|(file, now)| mods.get(*file) == Some(now));
            let shared: BTreeSet<_> = shared.map(|(file, _)| file.clone()).collect();
            let lacks = then.len() - shared.len();
            let fits = record.launch == launch.base && lacks <= shared.len();
            fits.then_some((shared, lacks, record))
        };
        let records = store.all().ok()?.into_iter();
        let found = records.filter_map(|(_, record)| shared(record?));
        let (mods, lacks, record) =
            found.min_by_key(|(shared, lacks, _)| (Reverse(shared.len()), *lacks))?;
        let linked = Linked::of(&record, store, launch, None, &op, &library)?;
        Some(Lent {
            linked,
            mods,
            lacks_some: lacks > 0,
        })
    };
    tokio::task::spawn_blocking(find).await.ok()?
}

/// Every instance that has something here, including those that were deleted since.
pub(super) fn instances(storage: &MetadataStore) -> Vec<InstanceId> {
    let rows = storage.read::<_, StorageError>(|db| {
        let mut query = db.prepare(
            "SELECT instance FROM linked_launches UNION SELECT instance FROM runtime_uses
             LIMIT 256",
        )?;
        Ok(query
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?)
    });
    let rows = rows.unwrap_or_default();
    rows.iter().filter_map(|id| id.parse().ok()).collect()
}

/// Gives up everything that a deleted instance used. The next pass removes it.
pub(super) fn forget(storage: &MetadataStore, instance: &InstanceId) -> io::Result<()> {
    storage
        .execute(
            "DELETE FROM linked_launches WHERE instance=?1",
            [instance.to_string()],
        )
        .map_err(io::Error::other)?;
    delivery::forget(storage, instance)
}

/// The pass after all wanted launches are prepared.
pub(super) fn clean(
    storage: &Arc<MetadataStore>,
    op: &ManagedLibraryOperation,
    stop: &Stop,
) -> io::Result<()> {
    delivery::forget_unclaimed(storage)?;
    let store = Store {
        db: storage.clone(),
        instance: String::new(),
    };
    store.sweep(op, stop)
}

impl Linked {
    fn of(
        record: &Record,
        store: Store,
        launch: Launch,
        mods: Option<ModSet>,
        op: &ManagedLibraryOperation,
        library: &Path,
    ) -> Option<Self> {
        let names = record.outputs().map(|(output, kind)| output.name(kind));
        let published = op.use_published(names).ok()?;
        let files = record.open(op).ok()?;
        let paths = record
            .outputs()
            .map(|(output, kind)| output.path(library, kind));
        let paths = paths.map(|path| path.map(PathBuf::from));
        let paths = paths.collect::<io::Result<_>>().ok()?;
        let image = record.image(&launch, library);
        let mut properties = Vec::new();
        let mut loaders = Vec::new();
        if let Some(classes) = &record.classes {
            let table = classes.table.path(library, "tab").ok()?;
            properties.push(format!("-Daxial.table={table}"));
            for (original, patched) in launch.loaders.iter().zip(&classes.loaders) {
                loaders.push((original.clone(), patched.path(library, "jar").ok()?));
            }
        }
        if let Some(image) = image {
            let paths = image.iter().map(|image| image.path(library, "jsa"));
            let paths = paths.collect::<io::Result<Vec<_>>>().ok()?;
            properties.push(format!(
                "-XX:SharedArchiveFile={}",
                paths.join(PATH_SEPARATOR)
            ));
            // Otherwise the VM moves the image to a random address, which copies
            // nearly all of it into the memory of the game.
            if launch.java <= LAST_KNOWN_JAVA {
                properties.push("-XX:+UnlockDiagnosticVMOptions".into());
                properties.push("-XX:ArchiveRelocationMode=0".into());
            }
            properties.push(format!("{METADATA_LIMIT}256M"));
            if launch.java == 17 {
                properties.push(MARKING_START.into());
            }
        }
        if properties.is_empty() {
            return None;
        }
        Some(Self {
            store,
            inputs: launch.inputs,
            main: launch.main,
            folders: launch.folders,
            arguments: launch.arguments,
            loaders,
            properties,
            mods,
            files,
            paths,
            _published: published,
        })
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub(super) fn size(&self) -> u64 {
        self.files.iter().map(|file| file.size()).sum()
    }

    /// Called once in the admitted spawn section. Anything that changed leaves the command as it was.
    pub(super) fn apply<'a>(&self, stock: Cow<'a, [String]>) -> (bool, Cow<'a, [String]>) {
        if self.files.iter().any(|file| file.revalidate().is_err())
            || self.mods.as_ref().is_some_and(|mods| !mods.valid())
            || arguments(&stock, &self.main, &self.folders) != self.arguments
        {
            return (false, stock);
        }
        let mut args = stock.to_vec();
        let limits = |arg: &String| arg.starts_with(METADATA_LIMIT);
        if self.properties.iter().any(limits) {
            // The last one counts, and an ordinary start has a lower one.
            args.retain(|arg| !limits(arg));
        }
        for (original, patched) in &self.loaders {
            if replace(&mut args, original, patched).is_err() {
                return (false, stock);
            }
        }
        args.splice(0..0, self.properties.iter().cloned());
        (true, Cow::Owned(args))
    }

    /// The game failed with it. It must not fail the same way twice.
    pub(super) fn refuse(&self) -> io::Result<()> {
        self.store.refuse(&self.inputs)
    }
}

#[cfg(test)]
mod tests;
