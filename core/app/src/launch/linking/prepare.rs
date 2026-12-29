//! Links one launch ahead of Play.

use super::{
    Launch,
    arguments::{archives, class_path, module_paths, own_classes, replace},
    records::{Classes, Image, REFUSED, Record, Store},
    refused, settings,
    translated::{self, Translated, Untranslated, waits_for_start},
};
use crate::{
    files::ScopedDirectory,
    instances::model::InstanceId,
    launch::{
        compiler::{self, Output, java_home, java_path},
        model::ValidatedLaunchCommand,
        mods::ModSet,
        start,
        tool::{self, Stop, blocking},
    },
    storage::MetadataStore,
};
use axial_minecraft::{
    launch::PATH_SEPARATOR,
    managed_path::{ManagedLibraryOperation, ManagedWorkspace},
    portable_path::PortableRelativePath,
};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

/// The same launch failed this often, so it stays as it is.
pub(super) const PATIENCE: i64 = 2;

/// Whether a launch stays an ordinary one. Without its image alone it still has its table.
pub(super) fn is_over(failures: i64, record: Option<&Record>) -> bool {
    failures == REFUSED || failures >= PATIENCE && record.is_none()
}

/// The system allocator on Apple Silicon spreads over the address that the VM
/// prefers for an image. Nothing else uses this one.
const BASE: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("-XX:SharedBaseAddress=0x3c000000000")
} else {
    None
};
/// The VM compares these with the ones of the image, and Java 25 prints an error for each difference.
const MODULE_OPTIONS: [&str; 5] = [
    "--add-modules",
    "--add-exports",
    "--add-opens",
    "--add-reads",
    "--enable-native-access",
];
/// What a VM needs for [Origins](../../../../../runtime/compiler/Origins.java), whose archive ends the class path.
const PLAIN_ORIGINS: [&str; 2] = [
    "--add-opens=java.base/jdk.internal.loader=ALL-UNNAMED",
    "-Djava.system.class.loader=axial.Origins",
];
/// Loaders remap the game and foreign mods into these folders on a first launch.
pub(in crate::launch) const LOADER_CACHES: [&str; 3] = [".fabric", ".cache", translated::FOLDER];
/// Room for one large pack and for everything else on the disk.
const HEADROOM: u64 = 3 << 30;

/// Everything that one preparation ahead of Play needs. Its command already
/// uses the copy of the game folder and names no account.
pub(in crate::launch) struct Preparation {
    pub(in crate::launch) storage: Arc<MetadataStore>,
    pub(in crate::launch) instance: InstanceId,
    pub(in crate::launch) command: ValidatedLaunchCommand,
    pub(in crate::launch) mods: Option<ModSet>,
    pub(in crate::launch) game: ScopedDirectory,
    /// Runs the compiler, not the game.
    pub(in crate::launch) host: PathBuf,
    pub(in crate::launch) memory_mb: u64,
    pub(in crate::launch) stop: Stop,
}

/// A game without one of its changes starts more slowly and says nothing about it.
fn left_out(printed: &[u8]) {
    for line in String::from_utf8_lossy(printed).lines() {
        if line.contains("Refusal[") || line.starts_with("UNCHANGED") {
            // What follows can name a folder of the player.
            let part = line.split(':').next().unwrap_or(line);
            tracing::debug!(part, "The game keeps its own code for one part");
        }
    }
}

/// Whether the VM finds this archive for an image. Up to Java 21 it looks for the
/// file under the address that a module or a class came from: Java 17 as it is,
/// with `%20` for a space, and Java 21 as UTF-8, which Windows does not expect.
fn finds_archive(java: u32, archive: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || r"/\:;@&=+$,_-!.~'()*".contains(c);
    match java {
        ..21 => archive.chars().all(is_plain),
        21 => !cfg!(windows) || archive.is_ascii(),
        _ => true,
    }
}

/// Java 17 on Windows takes no list with classes of a loader. A second run loads
/// them and puts them on top of an image that must know no modules, no entry point
/// and no class that Java's own loader does not have.
const TWO_RUNS: bool = cfg!(windows);

/// What decides the contents of a class image and whether the VM accepts it.
pub(super) struct Dump {
    pub(super) inputs: String,
    pub(super) class_path: String,
    pub(super) options: Vec<String>,
    /// The class path and the options of a second run.
    pub(super) second: Option<(String, Vec<String>)>,
    /// Every archive that the image can take a class from.
    pub(super) archives: String,
    /// The class path before the loader took over its libraries.
    pub(super) libraries: String,
    /// The entry point, which every start adds to the classes of Java itself.
    entry: String,
}

impl Dump {
    pub(super) fn of(
        launch: &Launch,
        classes: Option<&Classes>,
        library: &Path,
    ) -> io::Result<Self> {
        let mut args = launch.args.clone();
        args.truncate(
            args.iter()
                .position(|arg| *arg == launch.main)
                .ok_or_else(refused)?,
        );
        let class_path = class_path(&args).ok_or_else(refused)?;
        let libraries = args[class_path].clone();
        if let Some(classes) = classes {
            for (original, patched) in launch.loaders.iter().zip(&classes.loaders) {
                replace(&mut args, original, &patched.path(library, "jar")?)?;
            }
            if !launch.shares_libraries {
                let loader = classes.loaders.first().ok_or_else(refused)?;
                args[class_path] = own_classes(&args[class_path], &loader.path(library, "jar")?);
            }
        }
        let mut options = Vec::new();
        for (i, flag) in module_paths(&args) {
            if flag == 0 {
                options.push(args[i - 1].clone());
            }
            options.push(args[i].clone());
        }
        for (i, arg) in args.iter().enumerate() {
            match arg.split_once('=') {
                Some((name, _)) if MODULE_OPTIONS.contains(&name) => options.push(arg.clone()),
                None if MODULE_OPTIONS.contains(&arg.as_str()) => {
                    options.extend(args[i..].iter().take(2).cloned());
                }
                _ => {}
            }
        }
        let mut class_path = args[class_path].clone();
        let second = (TWO_RUNS && launch.java == 17 && classes.is_some())
            .then(|| (class_path.clone(), options.clone()));
        // A module that is not found ends the dump, while an image without modules works.
        let has_modules = second.is_none()
            && module_paths(&args)
                .flat_map(|(i, flag)| args[i][flag..].split(PATH_SEPARATOR))
                .all(|archive| finds_archive(launch.java, archive));
        if !has_modules {
            options.clear();
        }
        let all = archives(&args);
        let entry = start::path(library)?;
        let mut archives = if has_modules {
            all.clone()
        } else {
            class_path
                .split(PATH_SEPARATOR)
                .map(str::to_owned)
                .collect()
        };
        archives.push(entry.clone());
        // The class path is in the same library as the compiler. Under plain addresses
        // an older Java finds what Java 21 finds.
        let compiler = compiler::path(library)?;
        if !finds_archive(launch.java, &compiler) && finds_archive(21, &compiler) {
            options.extend(PLAIN_ORIGINS.map(str::to_owned));
            class_path = [&class_path, &compiler]
                .map(String::as_str)
                .join(PATH_SEPARATOR);
        }
        let mut inputs = Sha256::new();
        for part in [
            launch.program.as_os_str().as_encoded_bytes(),
            class_path.as_bytes(),
            entry.as_bytes(),
        ]
        .into_iter()
        .chain(options.iter().map(String::as_bytes))
        .chain(
            second
                .iter()
                .flat_map(|(_, options)| options.iter().map(String::as_bytes)),
        )
        .chain(classes.map(|classes| classes.table.sha256.as_bytes()))
        .chain(launch.layout.iter().map(String::as_bytes))
        .chain(BASE.map(str::as_bytes))
        {
            inputs.update(part);
            inputs.update([0]);
        }
        // The VM compares these itself, and without a match it shares no class at all.
        let stamp = |file: &Path| {
            let file = fs::metadata(file).ok()?;
            let time = file.modified().ok()?;
            let time = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
            Some([file.len(), time.as_secs()])
        };
        let java = Path::new(&java_home(&launch.program)?).join("lib/modules");
        for file in all
            .iter()
            .map(Path::new)
            .chain([Path::new(&entry), java.as_path()])
        {
            for part in stamp(file).unwrap_or_default() {
                inputs.update(part.to_le_bytes());
            }
        }
        Ok(Self {
            inputs: hex::encode(inputs.finalize()),
            archives: archives.join(PATH_SEPARATOR),
            libraries,
            class_path,
            options,
            second,
            entry,
        })
    }
}

/// The loader did not start on a newer Java. The next preparation uses the one of its release.
#[derive(Debug, thiserror::Error)]
#[error("the launch keeps the Java of its release")]
struct OtherJava;

pub(in crate::launch) fn has_other_java(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|error| error.is::<OtherJava>())
}

/// The game folder of a rehearsal, inside the library.
pub(in crate::launch) fn folder(library: &Path) -> PathBuf {
    library
        .join(ManagedLibraryOperation::WORKSPACE)
        .join("game")
}

impl Preparation {
    /// Links this launch unless that already happened.
    pub(in crate::launch) async fn run(self) -> io::Result<()> {
        let Some(launch) = Launch::of(&self.command, self.mods.as_ref())
            .inspect_err(|error| tracing::info!(%error, "This launch cannot be linked"))?
        else {
            return Ok(());
        };
        let this = Arc::new((self, launch));
        let known = this.clone();
        let (failures, record, complete) = blocking(move || {
            let (this, launch) = &*known;
            let store = this.store();
            let (failures, record) = store.get(&launch.inputs).unwrap_or_default();
            let record = record
                .filter(|record| record.holds(&this.game) && record.open(this.library()).is_ok());
            if record.is_some() {
                store.touch(&launch.inputs)?;
            }
            let complete = record.as_ref().is_some_and(|record| match record.image {
                Image::Pending => false,
                Image::Absent => true,
                Image::Ready { .. } => record.image(launch, &this.command.library_dir).is_some(),
            });
            Ok((failures, record, complete))
        })
        .await?;
        if is_over(failures, record.as_ref()) {
            return Err(refused());
        }
        if complete || failures >= PATIENCE {
            return Ok(());
        }
        let op = this.0.library().clone();
        let workspace = Arc::new(blocking(move || op.workspace()).await?);
        let result = Self::prepare(this.clone(), workspace.clone(), record, failures).await;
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
                && !waits_for_start(error)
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
        failures: i64,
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
                let classes = match this.1.loaders.is_empty() {
                    false => Some(
                        Self::link(this.clone(), workspace.clone())
                            .await
                            .inspect_err(|error| tracing::debug!(%error, "Linking ended"))?,
                    ),
                    true => None,
                };
                Record {
                    compiler: compiler::digest().into(),
                    launch: this.1.base,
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
                        matches!(image, Image::Ready { inputs, outputs }
                            if *inputs == wanted && outputs.iter().all(|output| output.open(source.0.library(), "jsa").is_ok()))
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
                    tracing::info!(%error, "This launch has no class image yet");
                    let store = this.0.store();
                    return blocking(move || {
                        store.put(&this.1.inputs, failures + 1, Some(&record))
                    })
                    .await;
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
        compiler::command(&self.host, &self.command.library_dir, memory_mb, properties)
    }

    /// A verdict on a newer Java sends the launch back to the one of its release.
    async fn refuse_java(&self, error: io::Error) -> io::Result<io::Error> {
        if tool::is_verdict(&error)
            && let Some(newer) = &self.command.newer
        {
            newer.refuse().await?;
            return Ok(io::Error::other(OtherJava));
        }
        Ok(error)
    }

    async fn link(
        this: Arc<(Self, Launch)>,
        workspace: Arc<ManagedWorkspace>,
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
        let opens_window = ["securejarhandler", "securemodules", "fancymodloader"]
            .iter()
            .any(|loader| launch.loaders[0].contains(loader));
        let (copy, there, copied, digests) = blocking(move || {
            let there = Translated::of(&source.0.game)?;
            let copy = settings::Copy::of(&source.0.game, target, opens_window)?;
            let copied = Translated::of(&settings::copied(&source.0.game)?)?;
            let digest = |jar| io::Result::Ok(hex::encode(Sha256::digest(fs::read(jar)?)));
            let digests: io::Result<Vec<_>> = source.1.loaders.iter().map(digest).collect();
            Ok((copy, there, copied, digests?))
        })
        .await?;

        let mut args = launch.args.clone();
        let mut loaders = Vec::new();
        for (original, digest) in launch.loaders.iter().zip(&digests) {
            let mut command = own.compiler(512, &[])?;
            command.args(["loader", original, digest]);
            let frame = tool::run(command, &own.stop).await?;
            let source = this.clone();
            let patched = blocking(move || {
                let jar = compiler::printed(&frame)?;
                let (sha, file) = source.0.library().publish_compiled(jar, "jar")?;
                Output::of(hex::encode(sha), &file)
            })
            .await?;
            replace(&mut args, original, &patched.path(&library, "jar")?)?;
            loaders.push(patched);
        }

        let mut command = own.compiler(512, &[])?;
        let watch = java_path(&folder.join("watch.jar"))?;
        command.args(["watch", &java_home(&launch.program)?, &watch]);
        tool::run(command, &own.stop).await?;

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
                format!("-Daxial.sources={}", sources.join(PATH_SEPARATOR)),
                format!("-Daxial.mods={}", mods.join(PATH_SEPARATOR)),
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
        if launch.loaders[0].contains("securejarhandler") {
            // Minecraft 1.21.6 to 1.21.8 have the library that reads classes outside of every module.
            args.insert(
                0,
                "--add-reads=cpw.mods.securejarhandler=ALL-UNNAMED".into(),
            );
        }
        let mut command = tool::java(&launch.program);
        command.args(args).current_dir(&game);
        if let Err(error) = tool::run(command, &own.stop).await {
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
        let (settings, there, made) = blocking(move || {
            if source.0.mods.as_ref().is_some_and(|mods| !mods.valid()) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let made = Translated::of(&settings::copied(&source.0.game)?)?;
            if !there.is_empty() && made != copied {
                return Err(io::Error::other(Untranslated));
            }
            Ok((copy.settle(&source.0.game, &lookups)?, there, made))
        })
        .await?;

        let mut command =
            own.compiler(own.memory_mb, &[format!("-Daxial.java={}", launch.java)])?;
        command.args([
            "table",
            &path(folder.join("record"))?,
            &path(folder.join("table"))?,
            &archives(&launch.args).join(PATH_SEPARATOR),
        ]);
        match tool::run(command, &own.stop).await {
            Ok(printed) => left_out(&printed),
            Err(error) => return Err(own.refuse_java(error).await?),
        }
        let source = this.clone();
        blocking(move || {
            let (sha, file) = workspace.publish("table", "tab")?;
            fs::remove_file(folder.join("record"))?;
            let translated = source.0.keep_loader_caches(&workspace, there, &made)?;
            let mods = source.0.mods.as_ref();
            Ok(Classes {
                mods: mods.map_or_else(Default::default, |mods| mods.files().clone()),
                translated,
                loaders,
                table: Output::of(sha, &file)?,
                settings,
            })
        })
        .await
    }

    /// The loader did this work already. Returns the translated mods that Play will find.
    fn keep_loader_caches(
        &self,
        workspace: &ManagedWorkspace,
        there: Translated,
        made: &Translated,
    ) -> io::Result<Translated> {
        let mut kept = there;
        let game = self.game.read_projection()?;
        let game = game
            .strip_prefix(&self.command.library_dir)
            .map_err(|_| refused())?;
        let relative = |path: &Path| PortableRelativePath::from_path(path).map_err(|_| refused());
        for cache in LOADER_CACHES {
            // An instance that has one keeps it.
            let moved = workspace.release(
                &relative(&Path::new("game").join(cache))?,
                &relative(&game.join(cache))?,
            );
            if cache == translated::FOLDER && moved.is_ok() {
                kept = Translated::of(&self.game)?;
            }
        }
        // No other translation fits these classes.
        if kept.is_empty() != made.is_empty() || Translated::of(&self.game)? != kept {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(kept)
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
        let mut command = own.compiler(
            own.memory_mb,
            &[
                format!("-Daxial.home={}", java_home(&launch.program)?),
                format!("-Daxial.java={}", launch.java),
            ],
        )?;
        command.args([
            "image",
            &table,
            &java_path(&folder)?,
            &dump.archives,
            &dump.libraries,
        ]);
        tool::run(command, &own.stop).await?;
        let image = java_path(&folder.join("image"))?;
        let entry = start::option(&dump.entry);
        let mut command = tool::java(&launch.program);
        command
            // The list names its archive from here.
            .current_dir(java_path(&folder)?)
            .arg("-Xshare:dump")
            .arg(format!("-Xmx{}m", own.memory_mb))
            .args(BASE)
            .args(dump.second.is_none().then_some(&entry))
            .args(&launch.layout)
            .args(dump.options)
            .arg(format!(
                "-XX:SharedClassListFile={}",
                java_path(&folder.join("classes.lst"))?
            ))
            .arg(format!("-XX:SharedArchiveFile={image}"))
            .args(["-cp", &dump.class_path]);
        tool::run(command, &own.stop).await?;
        let mut names = vec!["image"];
        if let Some((class_path, options)) = dump.second {
            let mut command = tool::java(&launch.program);
            command
                .current_dir(java_path(&folder)?)
                .arg(format!("-Xmx{}m", own.memory_mb))
                .arg(entry)
                .args(&launch.layout)
                .args(options)
                .arg(format!("-XX:SharedArchiveFile={image}"))
                .arg(format!(
                    "-XX:ArchiveClassesAtExit={}",
                    java_path(&folder.join("second"))?
                ))
                .args(["-cp", &class_path, "axial.load.Image"])
                .args(["linked.jar", "second.lst"]);
            tool::run(command, &own.stop).await?;
            names.push("second");
        }
        blocking(move || {
            let publish = |name| {
                let (sha, file) = workspace.publish(name, "jsa")?;
                Output::of(sha, &file)
            };
            let outputs = names.into_iter().map(publish).collect::<io::Result<_>>()?;
            Ok(Image::Ready {
                inputs: dump.inputs,
                outputs,
            })
        })
        .await
    }
}
