//! Linked launches. Ahead of Play, a loader gives every class to its own
//! transformers once and the results go into one table. A class image then lets
//! the VM map those classes instead of parsing them. Both serve only the exact
//! launch that they were made for. Any other launch runs as if they did not exist.

mod settings;

use super::{
    delivery::{
        Execution, ModSet,
        enrollment::{self, Stop},
        planned,
    },
    model::ValidatedLaunchCommand,
    tool,
};
use crate::{
    files::ScopedDirectory,
    instances::model::InstanceId,
    storage::{MetadataStore, Migration, StorageError, rusqlite::OptionalExtension},
};
use axial_minecraft::{
    launch::java_path_argument,
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation, ManagedWorkspace, PublishedUse},
    portable_path::PortableRelativePath,
};
use serde::{Deserialize, Serialize};
use settings::Settings;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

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

/// The same launch failed this often, so it stays as it is.
const PATIENCE: i64 = 2;
/// The last Java whose diagnostic options were checked.
const LAST_KNOWN_JAVA: u32 = 25;
/// The system allocator on Apple Silicon spreads over the address that the VM
/// prefers for an image. Nothing else uses this one.
const BASE: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("-XX:SharedBaseAddress=0x3c000000000")
} else {
    None
};
const REFUSED: i64 = i64::MAX;
/// All tables and images together. The launches played last keep theirs.
const BUDGET: u64 = 8 << 30;
/// Room for one large pack and for everything else on the disk.
const HEADROOM: u64 = 3 << 30;

/// The libraries that load the classes of a game with mods, by their folder. A
/// launch uses the first one that it has.
const LOADERS: [&str; 8] = [
    "net/fabricmc/fabric-loader",
    "org/quiltmc/quilt-loader",
    "net/minecraft/launchwrapper",
    "net/minecraftforge/securemodules",
    "cpw/mods/securejarhandler",
    "net/neoforged/fancymodloader/securejarhandler",
    "net/neoforged/fancymodloader/loader",
    "cpw/mods/modlauncher",
];
const SEPARATOR: &str = if cfg!(windows) { ";" } else { ":" };

/// Java cannot use every path that this system can open.
pub(super) fn java_path(path: &Path) -> io::Result<String> {
    java_path_argument(path).map_err(io::Error::other)
}

fn refused() -> io::Error {
    io::Error::other("the launch cannot be linked")
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Output {
    sha256: String,
    size: u64,
    /// The file as Axial published it. Any other one was written by someone else.
    revision: String,
}

impl Output {
    fn of(sha256: String, file: &ManagedLibraryFile) -> io::Result<Self> {
        Ok(Self {
            sha256,
            size: file.size(),
            revision: hex::encode(file.revision_observation().witness()?),
        })
    }

    fn name(&self, extension: &str) -> String {
        format!("{}.{extension}", self.sha256)
    }

    fn open(
        &self,
        op: &ManagedLibraryOperation,
        extension: &str,
    ) -> io::Result<ManagedLibraryFile> {
        let path = PortableRelativePath::new_exact(&format!("compiled/{}", self.name(extension)))
            .map_err(|_| refused())?;
        let file = op.observe_file(&path)?.ok_or_else(refused)?;
        let revision = hex::encode(file.revision_observation().witness()?);
        if revision != self.revision {
            return Err(refused());
        }
        Ok(file)
    }

    fn path(&self, library: &Path, extension: &str) -> io::Result<String> {
        java_path(&library.join("compiled").join(self.name(extension)))
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Image {
    Pending,
    /// This VM cannot use one.
    Absent,
    /// Launches with equal inputs share one image.
    Ready {
        inputs: String,
        output: Output,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Classes {
    loader: Output,
    table: Output,
    settings: Settings,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// Another compiler never uses this record.
    compiler: String,
    classes: Option<Classes>,
    image: Image,
}

impl Record {
    fn outputs(&self) -> impl Iterator<Item = (&Output, &'static str)> {
        let image = match &self.image {
            Image::Ready { output, .. } => Some((output, "jsa")),
            Image::Pending | Image::Absent => None,
        };
        self.classes
            .iter()
            .flat_map(|classes| [(&classes.loader, "jar"), (&classes.table, "tab")])
            .chain(image)
    }

    fn open(
        &self,
        op: &ManagedLibraryOperation,
        game: &ScopedDirectory,
    ) -> io::Result<Vec<ManagedLibraryFile>> {
        if let Some(classes) = &self.classes
            && !classes.settings.hold(game)
        {
            return Err(refused());
        }
        self.outputs()
            .map(|(output, extension)| output.open(op, extension))
            .collect()
    }
}

/// One exact launch, without its account, memory and window.
struct Launch {
    program: PathBuf,
    java: u32,
    main: String,
    args: Vec<String>,
    folders: Vec<String>,
    loader: Option<String>,
    shares_libraries: bool,
    arguments: [u8; 32],
    inputs: [u8; 32],
}

/// The arguments that can change a class. VM options cannot. Neither can what
/// the launcher and the account are called, nor the names of `folders` that
/// belong to this one launch.
fn arguments(args: &[String], main: &str, folders: &[String]) -> [u8; 32] {
    const UNRELATED: [&str; 3] = ["-X", "-Dminecraft.launcher.", "-Dminecraft.api."];
    let mut digest = Sha256::new();
    for arg in args.iter().take_while(|arg| *arg != main) {
        if UNRELATED.iter().any(|prefix| arg.starts_with(prefix)) {
            continue;
        }
        digest.update(
            folders
                .iter()
                .fold(arg.clone(), |arg, path| arg.replace(path, "")),
        );
        digest.update([0]);
    }
    digest.finalize().into()
}

fn class_path(args: &[String]) -> Option<usize> {
    args.iter()
        .position(|arg| matches!(arg.as_str(), "-cp" | "-classpath" | "--class-path"))
        .map(|flag| flag + 1)
        .filter(|value| *value < args.len())
}

/// Each module path with the index of its argument and the length of its flag.
fn module_paths(args: &[String]) -> impl Iterator<Item = (usize, usize)> {
    const FLAG: &str = "--module-path=";
    args.iter().enumerate().filter_map(|(i, arg)| {
        if arg.starts_with(FLAG) {
            Some((i, FLAG.len()))
        } else if i > 0 && matches!(args[i - 1].as_str(), "-p" | "--module-path") {
            Some((i, 0))
        } else {
            None
        }
    })
}

fn archives(args: &[String]) -> Vec<String> {
    class_path(args)
        .map(|value| args[value].as_str())
        .into_iter()
        .chain(module_paths(args).map(|(i, flag)| &args[i][flag..]))
        .flat_map(|paths| paths.split(SEPARATOR).map(str::to_owned))
        .collect()
}

/// Puts the patched loader where the original stands. A module must not also be on the class path.
fn replace(args: &mut [String], original: &str, patched: &str) -> io::Result<()> {
    let paths: Vec<_> = module_paths(args).collect();
    let mut module = false;
    for (i, flag) in paths {
        let (prefix, value) = args[i].split_at(flag);
        if value.split(SEPARATOR).any(|path| path == original) {
            let value: Vec<_> = value
                .split(SEPARATOR)
                .map(|path| if path == original { patched } else { path })
                .collect();
            args[i] = format!("{prefix}{}", value.join(SEPARATOR));
            module = true;
        }
    }
    let value = class_path(args).ok_or_else(refused)?;
    let mut found = module;
    let paths: Vec<_> = args[value]
        .split(SEPARATOR)
        .filter_map(|path| {
            if path != original {
                return Some(path);
            }
            found = true;
            (!module).then_some(patched)
        })
        .collect();
    args[value] = paths.join(SEPARATOR);
    found.then_some(()).ok_or_else(refused)
}

/// The archive with the class loader of the game and which of the known ones it
/// is. Two archives of one kind leave no answer.
fn loader(archives: Vec<String>, libraries: &str) -> io::Result<Option<(&'static str, String)>> {
    let kind = |path: &str| {
        let path = Path::new(path).strip_prefix(libraries).ok()?;
        let names: Vec<_> = path.iter().filter_map(OsStr::to_str).collect();
        let folder = names[..names.len().checked_sub(2)?].join("/");
        LOADERS.iter().position(|loader| *loader == folder)
    };
    let found: BTreeSet<_> = archives
        .into_iter()
        .filter_map(|path| kind(&path).map(|kind| (kind, path)))
        .collect();
    let mut found = found.into_iter();
    let Some((first, path)) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some_and(|(second, _)| second == first) {
        return Err(refused());
    }
    Ok(Some((LOADERS[first], path)))
}

/// The loader that leaves the libraries of the game to the class path.
const SHARED_LIBRARIES: &str = "cpw/mods/modlauncher";

/// The start of a class path that serves the loader itself. Most loaders define
/// every later class, and the VM compares each of those with each entry here.
fn own_classes(class_path: &str, patched: &str) -> String {
    let paths: Vec<_> = class_path.split(SEPARATOR).collect();
    let last = paths.iter().position(|path| *path == patched);
    paths[..=last.unwrap_or(0)].join(SEPARATOR)
}

impl Launch {
    fn of(command: &ValidatedLaunchCommand, mods: Option<&ModSet>) -> Option<Self> {
        let Execution { args, .. } = planned(command.delivery.as_ref(), &command.args);
        let java = command.runtime.info().major;
        let program = command.program().to_owned();
        let version = command.installed.version();
        let main = version.main_class.clone();
        let natives = command.prepared_natives.as_ref();
        let folders = std::iter::once(command.cwd.as_path())
            .chain(natives.map(|natives| natives.path()))
            .map(java_path_argument)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let libraries = java_path_argument(&command.library_dir.join("libraries")).ok()?;
        let jvm = args.iter().position(|arg| *arg == main)?;
        let loader = match mods {
            Some(_) => loader(archives(&args[..jvm]), &libraries).ok()?,
            None => None,
        };
        // Neither product exists for the remaining launches.
        if loader.is_none() && java < 17 {
            return None;
        }
        let shares_libraries = loader
            .as_ref()
            .is_some_and(|(kind, _)| *kind == SHARED_LIBRARIES);
        let loader = loader.map(|(_, path)| path);
        let arguments = arguments(&args, &main, &folders);
        let mut inputs = Sha256::new();
        inputs.update(super::delivery::compiler_digest());
        inputs.update([0]);
        inputs.update(&version.id);
        inputs.update([0]);
        inputs.update(command.installed.code_digest());
        inputs.update(mods.map_or([0; 32], ModSet::digest));
        inputs.update(program.as_os_str().as_encoded_bytes());
        inputs.update([0]);
        inputs.update(arguments);
        Some(Self {
            program,
            java,
            main,
            args: args.into_owned(),
            folders,
            loader,
            shares_libraries,
            arguments,
            inputs: inputs.finalize().into(),
        })
    }

    fn home(&self) -> io::Result<String> {
        let folder = self.program.parent().and_then(Path::parent);
        java_path(folder.ok_or_else(refused)?)
    }
}

#[derive(Clone)]
struct Store {
    db: Arc<MetadataStore>,
    /// The instance whose launch this is. Equal instances share one record.
    instance: String,
}

impl Store {
    fn get(&self, inputs: &[u8; 32]) -> Option<(i64, Option<Record>)> {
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
    fn put(&self, inputs: &[u8; 32], failures: i64, record: Option<&Record>) -> io::Result<()> {
        let json = record.map(serde_json::to_string).transpose()?;
        self.write(
            "INSERT OR REPLACE INTO linked_launches(inputs,instance,failures,record,used)
             VALUES (?1,?2,?3,?4,?5)",
            (inputs.as_slice(), &self.instance, failures, json, now()),
        )?;
        if record.is_some() {
            self.change(
                "DELETE FROM linked_launches
                 WHERE instance=?1 AND inputs<>?2 AND record IS NOT NULL",
                (&self.instance, inputs.as_slice()),
            )?;
        }
        Ok(())
    }

    fn touch(&self, inputs: &[u8; 32]) -> io::Result<()> {
        self.write(
            "UPDATE linked_launches SET used=?2, instance=?3 WHERE inputs=?1",
            (inputs.as_slice(), now(), &self.instance),
        )
    }

    fn write(&self, sql: &str, values: impl crate::storage::rusqlite::Params) -> io::Result<()> {
        (self.change(sql, values)? == 1)
            .then_some(())
            .ok_or_else(refused)
    }

    fn change(
        &self,
        sql: &str,
        values: impl crate::storage::rusqlite::Params,
    ) -> io::Result<usize> {
        self.db
            .transaction::<_, StorageError>(|tx| Ok(tx.execute(sql, values)?))
            .map_err(|_| refused())
    }

    /// What this instance holds now. A change to its mods or settings gives most of it back.
    fn own_bytes(&self) -> io::Result<u64> {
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
    fn all(&self) -> io::Result<Vec<([u8; 32], Option<Record>)>> {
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
                let current = super::delivery::compiler_digest();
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
    fn sweep(&self, op: &ManagedLibraryOperation, stop: &Stop) -> io::Result<()> {
        let mut kept = BTreeSet::new();
        let (mut bytes, mut full) = (0, false);
        for (inputs, record) in self.all()? {
            let added: Vec<_> = record
                .iter()
                .flat_map(Record::outputs)
                .map(|(output, extension)| (output.name(extension), output.size))
                .filter(|(name, _)| !kept.contains(name))
                .collect();
            let size: u64 = added.iter().map(|(_, size)| size).sum();
            full |= !kept.is_empty() && bytes + size > BUDGET;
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
        self.change(
            "DELETE FROM linked_launches WHERE rowid NOT IN (
                 SELECT rowid FROM linked_launches ORDER BY used DESC LIMIT 256
             )",
            [],
        )?;
        let compiler = super::delivery::compiler_digest();
        kept.extend(enrollment::needed(&self.db, op, compiler)?);
        op.sweep_published(|name| kept.contains(name) || stop())
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// A launch that can read its classes from the table and the image.
pub(crate) struct Linked {
    store: Store,
    inputs: [u8; 32],
    main: String,
    folders: Vec<String>,
    arguments: [u8; 32],
    loader: Option<(String, String)>,
    properties: Vec<String>,
    files: Vec<ManagedLibraryFile>,
    /// The game reads these files for as long as it runs.
    _published: PublishedUse,
}

pub(super) async fn lookup(
    storage: &Arc<MetadataStore>,
    instance: &InstanceId,
    command: &ValidatedLaunchCommand,
    mods: Option<&ModSet>,
    game: &ScopedDirectory,
) -> Option<Linked> {
    let launch = Launch::of(command, mods)?;
    let store = Store {
        db: storage.clone(),
        instance: instance.to_string(),
    };
    let op = command.library_operation.clone();
    let library = command.library_dir.clone();
    let game = game.clone();
    tokio::task::spawn_blocking(move || {
        let record = store.get(&launch.inputs)?.1?;
        let names = record.outputs().map(|(output, kind)| output.name(kind));
        let published = op.use_published(names).ok()?;
        let files = record.open(&op, &game).ok()?;
        let mut properties = Vec::new();
        let mut loader = None;
        if let Some(classes) = &record.classes {
            let table = classes.table.path(&library, "tab").ok()?;
            properties.push(format!("-Daxial.table={table}"));
            loader = Some((launch.loader?, classes.loader.path(&library, "jar").ok()?));
        }
        if let Image::Ready { output, .. } = &record.image {
            let image = output.path(&library, "jsa").ok()?;
            properties.push(format!("-XX:SharedArchiveFile={image}"));
            // Otherwise the VM moves the image to a random address, which copies
            // nearly all of it into the memory of the game.
            if launch.java <= LAST_KNOWN_JAVA {
                properties.push("-XX:+UnlockDiagnosticVMOptions".into());
                properties.push("-XX:ArchiveRelocationMode=0".into());
            }
        }
        (!properties.is_empty()).then_some(Linked {
            store,
            inputs: launch.inputs,
            main: launch.main,
            folders: launch.folders,
            arguments: launch.arguments,
            loader,
            properties,
            files,
            _published: published,
        })
    })
    .await
    .ok()?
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
pub(super) fn forget(storage: &Arc<MetadataStore>, instance: &InstanceId) -> io::Result<()> {
    let store = Store {
        db: storage.clone(),
        instance: instance.to_string(),
    };
    store.change(
        "DELETE FROM linked_launches WHERE instance=?1",
        [&store.instance],
    )?;
    enrollment::forget(storage, instance)
}

/// The pass after all wanted launches are prepared.
pub(super) fn clean(
    storage: &Arc<MetadataStore>,
    op: &ManagedLibraryOperation,
    stop: &Stop,
) -> io::Result<()> {
    enrollment::forget_unclaimed(storage)?;
    let store = Store {
        db: storage.clone(),
        instance: String::new(),
    };
    store.sweep(op, stop)
}

impl Linked {
    /// Called once in the admitted spawn section. Anything that changed leaves the command as it was.
    pub(super) fn apply<'a>(&self, stock: Cow<'a, [String]>) -> (bool, Cow<'a, [String]>) {
        if self.files.iter().any(|file| file.revalidate().is_err())
            || arguments(&stock, &self.main, &self.folders) != self.arguments
        {
            return (false, stock);
        }
        let mut args = stock.to_vec();
        if let Some((original, patched)) = &self.loader
            && replace(&mut args, original, patched).is_err()
        {
            return (false, stock);
        }
        args.splice(0..0, self.properties.iter().cloned());
        (true, Cow::Owned(args))
    }

    /// The game failed with it. It must not fail the same way twice.
    pub(super) fn refuse(&self) -> io::Result<()> {
        self.store.put(&self.inputs, REFUSED, None)
    }
}

/// Everything that one preparation ahead of Play needs. Its command already
/// uses the copy of the game folder and names no account.
pub(super) struct Preparation {
    pub(super) storage: Arc<MetadataStore>,
    pub(super) instance: InstanceId,
    pub(super) command: ValidatedLaunchCommand,
    pub(super) mods: Option<ModSet>,
    pub(super) game: ScopedDirectory,
    /// Runs the compiler, not the game.
    pub(super) host: PathBuf,
    pub(super) memory_mb: u64,
    pub(super) stop: Stop,
}

/// What decides the contents of a class image.
struct Dump {
    inputs: String,
    class_path: String,
    modules: Vec<String>,
    /// Every archive that can hold the classes of this launch.
    archives: String,
}

impl Dump {
    fn of(launch: &Launch, classes: Option<&Classes>, library: &Path) -> io::Result<Self> {
        let mut args = launch.args.clone();
        args.truncate(
            args.iter()
                .position(|arg| *arg == launch.main)
                .ok_or_else(refused)?,
        );
        let class_path = class_path(&args).ok_or_else(refused)?;
        if let (Some(classes), Some(original)) = (classes, &launch.loader) {
            let patched = classes.loader.path(library, "jar")?;
            replace(&mut args, original, &patched)?;
            if !launch.shares_libraries {
                args[class_path] = own_classes(&args[class_path], &patched);
            }
        }
        let mut modules = Vec::new();
        for (i, flag) in module_paths(&args) {
            if flag == 0 {
                modules.push(args[i - 1].clone());
            }
            modules.push(args[i].clone());
        }
        for (i, arg) in args.iter().enumerate() {
            if arg.starts_with("--add-modules=") {
                modules.push(arg.clone());
            } else if arg == "--add-modules" {
                modules.extend(args[i..].iter().take(2).cloned());
            }
        }
        let class_path = args[class_path].clone();
        let mut inputs = Sha256::new();
        for part in [
            launch.program.as_os_str().as_encoded_bytes(),
            class_path.as_bytes(),
        ]
        .into_iter()
        .chain(modules.iter().map(String::as_bytes))
        .chain(classes.map(|classes| classes.table.sha256.as_bytes()))
        .chain(BASE.map(str::as_bytes))
        {
            inputs.update(part);
            inputs.update([0]);
        }
        Ok(Self {
            inputs: hex::encode(inputs.finalize()),
            archives: archives(&args).join(SEPARATOR),
            class_path,
            modules,
        })
    }
}

/// The loader did not start on a newer Java. The next preparation uses the one of its release.
pub(super) fn has_other_java(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Unsupported
}

/// The game folder of a rehearsal, inside the library.
pub(super) fn folder(library: &Path) -> PathBuf {
    library
        .join(ManagedLibraryOperation::WORKSPACE)
        .join("game")
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

impl Preparation {
    /// Links this launch unless that already happened.
    pub(super) async fn run(self) -> io::Result<()> {
        let Some(launch) = Launch::of(&self.command, self.mods.as_ref()) else {
            return Ok(());
        };
        let this = Arc::new((self, launch));
        let known = this.clone();
        let (failures, record) = blocking(move || {
            let (this, launch) = &*known;
            let store = this.store();
            let (failures, record) = store.get(&launch.inputs).unwrap_or_default();
            let record = record.filter(|record| record.open(this.library(), &this.game).is_ok());
            if record.is_some() {
                store.touch(&launch.inputs)?;
            }
            Ok((failures, record))
        })
        .await?;
        let complete = record
            .as_ref()
            .is_some_and(|record| !matches!(record.image, Image::Pending));
        if complete || failures >= PATIENCE {
            return Ok(());
        }
        let op = this.0.library().clone();
        let workspace = Arc::new(blocking(move || op.workspace()).await?);
        let result = Self::prepare(this.clone(), workspace.clone(), record).await;
        let stopped = (this.0.stop)();
        blocking(move || {
            let (this, launch) = &*this;
            let store = this.store();
            if let Err(error) = &result
                && !stopped
                && !matches!(
                    error.kind(),
                    io::ErrorKind::StorageFull | io::ErrorKind::Interrupted
                )
                && !has_other_java(error)
            {
                store.put(&launch.inputs, failures + 1, None)?;
            }
            if let Ok(workspace) = Arc::try_unwrap(workspace) {
                workspace.clear()?;
            }
            result
        })
        .await
    }

    fn store(&self) -> Store {
        Store {
            db: self.storage.clone(),
            instance: self.instance.to_string(),
        }
    }

    fn library(&self) -> &ManagedLibraryOperation {
        &self.command.library_operation
    }

    async fn prepare(
        this: Arc<(Self, Launch)>,
        workspace: Arc<ManagedWorkspace>,
        record: Option<Record>,
    ) -> io::Result<()> {
        let source = this.clone();
        let images: Vec<_> = blocking(move || {
            let records = source.0.store().all()?;
            Ok(records
                .into_iter()
                .filter_map(|(_, record)| Some(record?.image))
                .collect())
        })
        .await?;
        let save = |record: &Record| {
            let (this, record) = (this.clone(), record.clone());
            blocking(move || this.0.store().put(&this.1.inputs, 0, Some(&record)))
        };
        let mut record = match record {
            Some(record) => record,
            None => {
                let classes = match &this.1.loader {
                    Some(loader) => Some(
                        Self::link(this.clone(), workspace.clone(), loader.clone())
                            .await
                            .inspect_err(|error| tracing::debug!(%error, "Linking ended"))?,
                    ),
                    None => None,
                };
                Record {
                    compiler: super::delivery::compiler_digest().into(),
                    classes,
                    image: Image::Pending,
                }
            }
        };
        let dump = (this.1.java >= 17)
            .then(|| {
                Dump::of(
                    &this.1,
                    record.classes.as_ref(),
                    &this.0.command.library_dir,
                )
            })
            .transpose()?;
        record.image = match &dump {
            None => Image::Absent,
            Some(dump) => {
                let (source, wanted) = (this.clone(), dump.inputs.clone());
                blocking(move || {
                    Ok(images.into_iter().find(|image| {
                        matches!(image, Image::Ready { inputs, output }
                            if *inputs == wanted && output.open(source.0.library(), "jsa").is_ok())
                    }))
                })
                .await?
                .unwrap_or(Image::Pending)
            }
        };
        // A launch can use the table while the image takes its time.
        save(&record).await?;
        if let (Some(dump), Image::Pending) = (dump, &record.image) {
            let source = this.clone();
            // The image needs the room, but not the success of this.
            let swept = blocking(move || {
                let (own, _) = &*source;
                own.store().sweep(own.library(), &own.stop)
            });
            if let Err(error) = swept.await {
                tracing::debug!(%error, "Old files stay for now");
            }
            let table = record.classes.as_ref().map(|classes| &classes.table);
            record.image = match Self::dump(this.clone(), workspace, table, dump).await {
                Ok(image) => image,
                Err(error)
                    if (this.0.stop)()
                        || error.kind() == io::ErrorKind::StorageFull
                        || record.classes.is_none() =>
                {
                    return Err(error);
                }
                Err(error) => {
                    tracing::debug!(%error, "This launch gets no class image");
                    Image::Absent
                }
            };
            save(&record).await?;
        }
        Ok(())
    }

    /// `spare` is what this work will free again.
    fn check_room(&self, spare: u64) -> io::Result<()> {
        if self
            .library()
            .available_bytes()
            .is_some_and(|free| free + spare < HEADROOM)
        {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }

    fn compiler(
        &self,
        memory_mb: u64,
        properties: &[String],
    ) -> io::Result<tokio::process::Command> {
        let jar = super::delivery::compiler_path(&self.command.library_dir);
        let mut command = tool::java(&self.host);
        command
            .arg(format!("-Xmx{memory_mb}m"))
            .args(properties)
            .arg("-jar")
            .arg(java_path(&jar)?);
        Ok(command)
    }

    /// A verdict on a newer Java sends the launch back to the one of its release.
    async fn refuse_java(&self, error: io::Error) -> io::Result<io::Error> {
        if tool::is_verdict(&error)
            && let Some(newer) = &self.command.newer
        {
            newer.refuse().await?;
            return Ok(io::ErrorKind::Unsupported.into());
        }
        Ok(error)
    }

    async fn link(
        this: Arc<(Self, Launch)>,
        workspace: Arc<ManagedWorkspace>,
        original: String,
    ) -> io::Result<Classes> {
        let (own, launch) = &*this;
        let source = this.clone();
        let spare = blocking(move || source.0.store().own_bytes()).await?;
        own.check_room(spare)?;
        let library = own.command.library_dir.clone();
        let folder = library.join(ManagedLibraryOperation::WORKSPACE);
        let game = folder.join("game");
        let source = this.clone();
        let target = game.clone();
        let jar = PathBuf::from(&original);
        let opens_window = ["securejarhandler", "securemodules", "fancymodloader"]
            .iter()
            .any(|loader| original.contains(loader));
        let (copy, digest) = blocking(move || {
            let copy = settings::Copy::of(&source.0.game, target, opens_window)?;
            Ok((copy, hex::encode(Sha256::digest(fs::read(jar)?))))
        })
        .await?;

        let mut command = own.compiler(512, &[])?;
        command.args(["loader", &original, &digest]);
        let frame = tool::run(command, Duration::from_secs(30), &own.stop).await?;
        let source = this.clone();
        let loader = blocking(move || {
            let (size, rest) = frame.split_first_chunk::<4>().ok_or_else(refused)?;
            let (sha, jar) = rest.split_first_chunk::<32>().ok_or_else(refused)?;
            if jar.len() != u32::from_be_bytes(*size) as usize || Sha256::digest(jar)[..] != *sha {
                return Err(refused());
            }
            let (sha, file) = source.0.library().publish_compiler_input(jar)?;
            Output::of(hex::encode(sha), &file)
        })
        .await?;

        let mut command = own.compiler(512, &[])?;
        let watch = java_path(&folder.join("watch.jar"))?;
        command.arg("watch").arg(launch.home()?).arg(&watch);
        tool::run(command, Duration::from_secs(30), &own.stop).await?;

        let mut args = launch.args.clone();
        replace(&mut args, &original, &loader.path(&library, "jar")?)?;
        let path = |path: PathBuf| java_path(&path);
        let sources = [
            library.join("libraries"),
            library.join("versions"),
            library.join("compiled"),
        ];
        let sources: Vec<_> = sources.into_iter().map(path).collect::<io::Result<_>>()?;
        let mods = [
            game.join("mods"),
            game.join("mods")
                .join(&own.command.installed.version().inherits_from),
        ];
        let mods: Vec<_> = mods.into_iter().map(path).collect::<io::Result<_>>()?;
        args.splice(
            0..0,
            [
                format!("-Daxial.link={}", path(folder.join("record"))?),
                format!("-Daxial.sources={}", sources.join(SEPARATOR)),
                format!("-Daxial.mods={}", mods.join(SEPARATOR)),
                if launch.java == 8 {
                    format!("-Xbootclasspath/p:{watch}")
                } else {
                    format!("--patch-module=java.base={watch}")
                },
                "-Djava.awt.headless=true".into(),
                // No launch asked for anything from the network.
                "-Dhttp.proxyHost=127.0.0.1".into(),
                "-Dhttp.proxyPort=9".into(),
                "-Dhttps.proxyHost=127.0.0.1".into(),
                "-Dhttps.proxyPort=9".into(),
                "-DsocksProxyHost=127.0.0.1".into(),
                "-DsocksProxyPort=9".into(),
            ],
        );
        let mut command = tool::java(&launch.program);
        command.args(args).current_dir(&game);
        if let Err(error) = tool::run(command, Duration::from_secs(300), &own.stop).await {
            if tool::is_verdict(&error) {
                let report = fs::read_to_string(folder.join("record.log")).unwrap_or_default();
                tracing::info!(
                    reason = tool::reason(&report),
                    "The loader could not link this launch"
                );
            }
            return Err(own.refuse_java(error).await?);
        }
        let source = this.clone();
        let lookups = folder.join("record.lookups");
        let settings = blocking(move || {
            if source.0.mods.as_ref().is_some_and(|mods| !mods.valid()) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            copy.settle(&source.0.game, &lookups)
        })
        .await?;

        let mut command =
            own.compiler(own.memory_mb, &[format!("-Daxial.java={}", launch.java)])?;
        command
            .arg("table")
            .arg(path(folder.join("record"))?)
            .arg(path(folder.join("table"))?);
        if let Err(error) = tool::run(command, Duration::from_secs(180), &own.stop).await {
            return Err(own.refuse_java(error).await?);
        }
        let source = this.clone();
        blocking(move || {
            let (sha, file) = workspace.publish("table", "tab")?;
            fs::remove_file(folder.join("record"))?;
            source.0.keep_loader_cache(&workspace)?;
            Ok(Classes {
                loader,
                table: Output::of(sha, &file)?,
                settings,
            })
        })
        .await
    }

    /// Loaders remap the game and foreign mods into these folders on a first launch. That happened already.
    fn keep_loader_cache(&self, workspace: &ManagedWorkspace) -> io::Result<()> {
        let game = self.game.read_projection()?;
        let game = game
            .strip_prefix(&self.command.library_dir)
            .map_err(|_| refused())?;
        let relative = |path: &Path| PortableRelativePath::from_path(path).map_err(|_| refused());
        for cache in [".fabric", ".cache", "mods/.connector"] {
            // An instance that has one keeps it.
            let _ = workspace.release(
                &relative(&Path::new("game").join(cache))?,
                &relative(&game.join(cache))?,
            );
        }
        Ok(())
    }

    async fn dump(
        this: Arc<(Self, Launch)>,
        workspace: Arc<ManagedWorkspace>,
        table: Option<&Output>,
        dump: Dump,
    ) -> io::Result<Image> {
        let (own, launch) = &*this;
        own.check_room(0)?;
        let library = own.command.library_dir.clone();
        let folder = library.join(ManagedLibraryOperation::WORKSPACE);
        let table = match table {
            Some(table) => table.path(&library, "tab")?,
            None => java_path(&folder.join("no-table"))?,
        };
        let mut command =
            own.compiler(own.memory_mb, &[format!("-Daxial.home={}", launch.home()?)])?;
        command
            .arg("image")
            .arg(table)
            .arg(java_path(&folder)?)
            .arg(dump.archives);
        tool::run(command, Duration::from_secs(120), &own.stop).await?;
        let mut command = tool::java(&launch.program);
        command
            .arg("-Xshare:dump")
            .arg(format!("-Xmx{}m", own.memory_mb))
            .args(BASE)
            .args(dump.modules)
            .arg(format!(
                "-XX:SharedClassListFile={}",
                java_path(&folder.join("classes.lst"))?
            ))
            .arg(format!(
                "-XX:SharedArchiveFile={}",
                java_path(&folder.join("image"))?
            ))
            .args(["-cp", &dump.class_path]);
        tool::run(command, Duration::from_secs(600), &own.stop).await?;
        blocking(move || {
            let (sha, file) = workspace.publish("image", "jsa")?;
            Ok(Image::Ready {
                inputs: dump.inputs,
                output: Output::of(sha, &file)?,
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests;
