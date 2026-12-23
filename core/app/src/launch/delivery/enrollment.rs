//! Only an admitted installation supplies paths. The metadata store retains
//! a digest of a completed receipt, never commands, executable paths or jars.
use super::*;
use crate::{
    files::{PortableName, ScopedDirectory},
    install::artifacts::{InstalledVersionReceipt, InventoryEvidence},
    instances::model::{Instance, InstanceId},
    storage::{MetadataStore, Migration, StorageError, rusqlite::OptionalExtension},
    tasks::CancellationToken,
};
use axial_minecraft::{ManagedRuntimeLaunchReceipt, VersionBundleReadGuard, rules::Environment};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use std::collections::BTreeSet;

const COMPILER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compiler.jar"));
const DIGEST: &str = include_str!("../../../../../runtime/compiler.sha256");

pub(crate) fn compiler_digest() -> &'static str {
    DIGEST.trim()
}

pub(crate) fn compiler_path(root: &Path) -> PathBuf {
    output(root, compiler_digest().into(), "jar").path
}

/// Ordinary development builds carry none.
pub(crate) fn has_compiler() -> bool {
    !COMPILER.is_empty()
}

pub(crate) fn publish_compiler(op: &ManagedLibraryOperation) -> io::Result<()> {
    op.publish_compiler_input(COMPILER).map(drop)
}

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

/// A row can also hold the answer of a check, which has no files: no or yes.
pub(crate) const ANSWERS: [[u8; 32]; 2] = [[0; 32], [1; 32]];

/// Whether work ahead of Play has to give way.
pub(crate) type Stop = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ModSet {
    game: ScopedDirectory,
    digest: [u8; 32],
}

impl ModSet {
    pub(crate) fn observe(game: &ScopedDirectory) -> io::Result<Self> {
        let name = PortableName::new_exact("mods").map_err(|_| refused())?;
        let mut digest = Sha256::new();
        match game.open_directory(&name) {
            Ok(dir) => dir.walk(4096, &mut |path, dir, name| {
                digest.update((path.len() as u64).to_le_bytes());
                digest.update(path.as_bytes());
                digest.update(dir.open_file(name)?.revision()?.observation().witness()?);
                Ok(())
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(Self {
            game: game.clone(),
            digest: digest.finalize().into(),
        })
    }

    pub(crate) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn directory(&self) -> io::Result<PathBuf> {
        Ok(self.game.read_projection()?.join("mods"))
    }

    pub(crate) fn valid(&self) -> bool {
        Self::observe(&self.game).is_ok_and(|set| set.digest == self.digest)
    }
}

fn input(path: PathBuf) -> Input {
    Input {
        path,
        sha256: String::new(),
    }
}

fn unique<'a>(mut files: impl Iterator<Item = &'a str>) -> io::Result<&'a str> {
    let path = files.next().ok_or_else(refused)?;
    if files.next().is_some() {
        return Err(refused());
    }
    Ok(path)
}

/// The archives of a modular Forge or NeoForge, which finds most of them itself.
#[derive(Debug, PartialEq)]
struct Modules<'a> {
    srg: Option<&'a str>,
    client: &'a str,
    patches: Option<&'a str>,
    libraries: Vec<&'a str>,
}

impl<'a> Modules<'a> {
    fn of(backend: Backend, installed: &BTreeSet<&'a str>) -> io::Result<Self> {
        let find = |prefix: &str, suffix: &str| {
            unique(
                installed
                    .iter()
                    .copied()
                    .filter(|p| p.starts_with(prefix) && p.ends_with(suffix)),
            )
        };
        let has = |prefix: &str, suffix: &str| {
            let mut paths = installed.iter();
            paths.any(|p| p.starts_with(prefix) && p.ends_with(suffix))
        };
        let mut srg = None;
        let loader = if backend == Backend::Forge {
            let config = "libraries/de/oceanlabs/mcp/mcp_config/";
            // Later loaders use the published names, some with a way back from the old ones.
            if has(config, ".zip") && !has(config, "-srg2off.jar") {
                srg = Some(find(config, ".zip")?);
            }
            "libraries/net/minecraftforge/forge/"
        } else {
            "libraries/net/neoforged/neoforge/"
        };
        let whole = "libraries/net/neoforged/minecraft-client-patched/";
        let patched = if has(whole, ".jar") {
            find(whole, ".jar")?
        } else {
            find(loader, "-client.jar")?
        };
        let mut libraries = vec![find(loader, "-universal.jar")?];
        let game = "libraries/net/minecraft/client/";
        let (client, patches) = if has(game, "-srg.jar") {
            libraries.push(find(game, "-extra.jar")?);
            (find(game, "-srg.jar")?, Some(patched))
        } else {
            // Later loaders keep the whole game in one archive.
            (patched, None)
        };
        if backend == Backend::Forge {
            for module in [
                "fmlcore",
                "javafmllanguage",
                "lowcodelanguage",
                "mclanguage",
            ] {
                let folder = format!("libraries/net/minecraftforge/{module}/");
                // The first loader with modules does not have each of them.
                if has(&folder, "") {
                    libraries.push(find(&folder, ".jar")?);
                }
            }
        }
        Ok(Self {
            srg,
            client,
            patches,
            libraries,
        })
    }
}

impl Build {
    fn discover(
        instance: &Instance,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
    ) -> io::Result<Self> {
        let version = installed.version();
        let game = instance.minecraft_version.as_str();
        let backend = match (instance.loader_key.as_str(), version.main_class.as_str()) {
            ("vanilla", "net.minecraft.client.main.Main") if version.id == game => Backend::Vanilla,
            ("vanilla", "net.minecraft.launchwrapper.Launch")
                if version.id == game
                    && version.downloads.client_mappings.is_none()
                    && version.libraries.iter().any(|library| {
                        library.name.starts_with("net.minecraft:launchwrapper:")
                    }) =>
            {
                Backend::Vanilla
            }
            ("fabric", "net.fabricmc.loader.impl.launch.knot.KnotClient") => Backend::Fabric,
            ("quilt", "org.quiltmc.loader.impl.launch.knot.KnotClient") => Backend::Quilt,
            (
                "neoforge",
                "cpw.mods.bootstraplauncher.BootstrapLauncher" | "net.neoforged.fml.startup.Client",
            ) => Backend::Neoforge,
            (
                "forge",
                "cpw.mods.bootstraplauncher.BootstrapLauncher"
                | "cpw.mods.modlauncher.Launcher"
                | "net.minecraftforge.bootstrap.BootstrapLauncher"
                | "net.minecraftforge.bootstrap.ForgeBootstrap",
            ) => Backend::Forge,
            _ => return Err(refused()),
        };
        if version.kind != "release"
            || version.id != instance.version_id
            || (backend != Backend::Vanilla
                && (!version.materialized || version.inherits_from != game))
        {
            return Err(refused());
        }
        let installed_paths: BTreeSet<_> = installed.library_paths().collect();
        let mut paths = BTreeSet::new();
        let mut libraries = Vec::new();
        for lib in axial_minecraft::resolve_libraries(version, root, env) {
            let file = input(lib.abs_path);
            if !installed_paths.contains(file.relative(root)?.as_str()) {
                return Err(refused());
            }
            if paths.insert(file.path.clone()) {
                libraries.push(file);
            }
        }
        let signed = input(installed.client_jar().into());
        let mut request = Request {
            java: version
                .java_for(game)
                .major_version
                .try_into()
                .map_err(|_| refused())?,
            namespace: "named".into(),
            libraries,
            client: signed.clone(),
            patches: Vec::new(),
            mappings: None,
            official: None,
        };
        let mut loader_libraries = Vec::new();
        if !(8..=25).contains(&request.java) {
            return Err(refused());
        }
        match backend {
            Backend::Fabric | Backend::Quilt if version.downloads.client_mappings.is_some() => {
                request.namespace = "intermediary".into();
                let path = root
                    .join("libraries")
                    .join(axial_minecraft::launch::maven_to_path(&format!(
                        "net.fabricmc:intermediary:{game}"
                    )));
                if !paths.contains(&path) {
                    return Err(refused());
                }
                request.mappings = Some(input(path));
            }
            Backend::Fabric | Backend::Quilt => {
                if installed_paths
                    .iter()
                    .any(|p| p.starts_with("libraries/net/fabricmc/intermediary/"))
                {
                    return Err(refused());
                }
            }
            Backend::Forge | Backend::Neoforge => {
                // The adapters for these loaders need modules.
                if request.java < 16 {
                    return Err(refused());
                }
                let modules = Modules::of(backend, &installed_paths)?;
                let file = |path: &str| input(root.join(path));
                if let Some(path) = modules.srg {
                    request.namespace = "srg".into();
                    request.mappings = Some(file(path));
                }
                request.client = file(modules.client);
                request.patches.extend(modules.patches.map(file));
                loader_libraries.extend(modules.libraries.into_iter().map(file));
            }
            Backend::Vanilla if version.downloads.client_mappings.is_some() => {
                request.namespace = "official".into()
            }
            Backend::Vanilla => {}
        }
        if request.namespace != "named" {
            let hash = &version
                .downloads
                .client_mappings
                .as_ref()
                .ok_or_else(refused)?
                .sha1;
            if hash.len() != 40 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(refused());
            }
            request.official = Some(input(root.join("compiled").join(format!("{hash}.txt"))));
        }
        let compiler = output(root, compiler_digest().into(), "jar");
        Ok(Self {
            backend,
            signed,
            request,
            loader_libraries,
            compiler,
        })
    }
}

#[derive(Clone)]
pub(crate) struct Job {
    build: Build,
    key: [u8; 32],
    base: VersionJson,
    root: PathBuf,
    op: ManagedLibraryOperation,
    mods: Option<ModSet>,
    storage: Arc<MetadataStore>,
}

#[derive(Default)]
pub(crate) struct Offer {
    pub(crate) ready: Option<Arc<Prepared>>,
    job: Option<Box<Job>>,
    changed: bool,
    key: [u8; 32],
}

impl Offer {
    pub(crate) async fn lookup(
        storage: Option<&Arc<MetadataStore>>,
        instance: &Instance,
        mods: Option<ModSet>,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
    ) -> Option<Self> {
        if !has_compiler() {
            return None;
        }
        let storage = storage?.clone();
        let build = Build::discover(instance, installed, root, env).ok()?;
        let mut base = installed.version().clone();
        base.id.clone_from(&instance.minecraft_version);
        let id = instance.version_id.clone();
        let root = root.to_owned();
        let op = op.clone();
        tokio::task::spawn_blocking(move || {
            if mods.is_none() && build.backend != Backend::Vanilla {
                return None;
            }
            Job {
                build,
                key: [0; 32],
                base,
                root,
                op,
                mods,
                storage,
            }
            .identified(&id)?
            .resolve()
        })
        .await
        .ok()?
    }

    /// Why a launch goes on without a delivery.
    pub(crate) fn missing(&self) -> &'static str {
        match &self.job {
            None => "incompatible",
            Some(_) if self.changed => "changed",
            Some(_) => "preparing",
        }
    }

    /// Records that this instance now uses the delivery that is ready, instead
    /// of the one that it had before its mods changed.
    pub(crate) fn claim(&self, storage: &MetadataStore, instance: &InstanceId) -> io::Result<()> {
        if self.ready.is_none() {
            return Ok(());
        }
        let instance = instance.to_string();
        storage
            .transaction::<_, StorageError>(|tx| {
                tx.execute(
                    "INSERT OR REPLACE INTO runtime_uses(instance,inputs) VALUES (?1,?2)",
                    (&instance, self.key.as_slice()),
                )?;
                Ok(())
            })
            .map_err(|_| refused())
    }

    pub(crate) fn job_key(&self) -> Option<[u8; 32]> {
        self.job.as_ref().map(|job| job.key)
    }

    pub(crate) fn into_job(self) -> Option<Box<Job>> {
        self.job
    }
}

/// The digest that is stored for these inputs, if any.
pub(crate) fn receipt(storage: &MetadataStore, key: &[u8; 32]) -> Option<Option<[u8; 32]>> {
    storage
        .read::<_, StorageError>(|db| {
            Ok(db
                .query_row(
                    "SELECT receipt FROM runtime_receipts WHERE inputs=?1",
                    [key.as_slice()],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .ok()
}

pub(crate) fn put_receipt(
    storage: &MetadataStore,
    key: &[u8; 32],
    receipt: &[u8],
) -> io::Result<()> {
    storage
        .transaction::<_, StorageError>(|tx| {
            if tx.execute(
                "INSERT OR REPLACE INTO runtime_receipts(inputs,receipt) VALUES (?1,?2)",
                (key.as_slice(), receipt),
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
        .map_err(|_| refused())
}

/// A deleted instance uses nothing.
pub(crate) fn forget(storage: &MetadataStore, instance: &InstanceId) -> io::Result<()> {
    let instance = instance.to_string();
    storage
        .transaction::<_, StorageError>(|tx| {
            tx.execute("DELETE FROM runtime_uses WHERE instance=?1", [&instance])?;
            Ok(())
        })
        .map_err(|_| refused())
}

/// Drops the receipts that no instance claimed. Called once the instances that
/// a player returns to had their turn. Any other one is prepared again.
pub(crate) fn forget_unclaimed(storage: &MetadataStore) -> io::Result<()> {
    storage
        .transaction::<_, StorageError>(|tx| {
            tx.execute(
                "DELETE FROM runtime_receipts WHERE receipt NOT IN (?1,?2)
                 AND inputs NOT IN (SELECT inputs FROM runtime_uses)",
                (ANSWERS[0].as_slice(), ANSWERS[1].as_slice()),
            )?;
            Ok(())
        })
        .map_err(|_| refused())
}

/// The names of all files that this compiler and its stored receipts need.
pub(crate) fn needed(
    storage: &MetadataStore,
    op: &ManagedLibraryOperation,
    compiler: &str,
) -> io::Result<BTreeSet<String>> {
    let pins = storage
        .read::<_, StorageError>(|db| {
            let mut query = db.prepare("SELECT receipt FROM runtime_receipts")?;
            Ok(query
                .query_map([], |row| row.get::<_, [u8; 32]>(0))?
                .collect::<Result<BTreeSet<_>, _>>()?)
        })
        .map_err(|_| refused())?;
    let mut names = BTreeSet::from([format!("{compiler}.jar")]);
    for pin in pins.iter().filter(|pin| !ANSWERS.contains(pin)) {
        let name = format!("{}.json", hex::encode(pin));
        let path = PortableRelativePath::new_exact(&format!("compiled/{name}"));
        let Some(file) = op.observe_file(&path.map_err(|_| refused())?)? else {
            continue;
        };
        // Nothing can use a damaged receipt or that of another compiler.
        let Ok(saved) = serde_json::from_slice::<Receipt>(&file.read_bounded(MAX_RECORD)?) else {
            continue;
        };
        if saved.manifest["compilerDigest"] != compiler {
            continue;
        }
        names.extend([name, format!("{}.jar", saved.artifact)]);
        let official = saved.inputs.into_iter().filter_map(|input| input.official);
        names.extend(official.map(|sha1| format!("{sha1}.txt")));
    }
    Ok(names)
}

impl Job {
    fn identified(mut self, id: &str) -> Option<Self> {
        let mut digest = Sha256::new();
        digest.update(
            serde_json::to_vec(&(
                id,
                self.build.backend,
                &self.base.id,
                self.build.request.java,
                &self.base.downloads,
                self.mods.as_ref().map(|m| m.digest),
            ))
            .ok()?,
        );
        // Bind ordered classpath and loader supplements before assigning any
        // digest from the receipt, whose evidence is sorted by path.
        for file in self.build.inputs() {
            let path = file.relative(&self.root).ok()?;
            digest.update(path.as_str().as_bytes());
            digest.update([0]);
        }
        self.key = digest.finalize().into();
        Some(self)
    }

    fn resolve(self) -> Option<Offer> {
        let pin = receipt(&self.storage, &self.key)?;
        if let Some(pin) = pin
            && let Ok(mut prepared) =
                self.build
                    .prepare(&self.op, &self.root, Path::new(""), &self.base, Some(pin))
        {
            prepared.mods = self.mods;
            return Some(Offer {
                ready: Some(Arc::new(prepared)),
                key: self.key,
                ..Offer::default()
            });
        }
        Some(Offer {
            job: Some(Box::new(self)),
            changed: pin.is_some(),
            ..Offer::default()
        })
    }

    fn publish(&self, prepared: &Prepared) -> io::Result<()> {
        let pin = hex::decode(prepared.receipt()).map_err(|_| refused())?;
        put_receipt(&self.storage, &self.key, &pin)
    }

    /// Optional work ahead of Play. It ends early once `stop` holds.
    pub(crate) async fn prepare(
        self: Box<Self>,
        inventory: Arc<InventoryEvidence>,
        runtime: ManagedRuntimeLaunchReceipt,
        cancel: &CancellationToken,
        stop: Stop,
    ) -> io::Result<()> {
        let work = process_physical_work();
        publish_compiler(&self.op)?;
        if stop() {
            return Err(refused());
        }
        let request = PhysicalWorkRequest::background(PhysicalIoClass::Heavy, 192 << 20);
        let admission = tokio::select! {
            () = cancel.cancelled() => return Err(refused()),
            admission = work.admit(request) => admission.map_err(|_| refused())?,
        };
        let mapping = if let Some(file) = &self.build.request.official
            && self.op.observe_file(&file.relative(&self.root)?)?.is_none()
        {
            Some(tokio::select! {
                () = cancel.cancelled() => return Err(refused()),
                data = axial_minecraft::download::acquire_client_mappings(&self.base) => {
                    data.map_err(|_| refused())?
                },
            })
        } else {
            None
        };
        admission
            .run_parallel(move |physical, workers| {
                let cancelled = || physical.is_cancelled() || stop();
                if cancelled() {
                    return Err(refused());
                }
                let _guard = VersionBundleReadGuard::acquire(&self.op).map_err(|_| refused())?;
                inventory.revalidate(&workers).map_err(|_| refused())?;
                if let Some(bytes) = mapping {
                    self.op.publish_client_mappings(&bytes)?;
                }
                let java = runtime.component().java_executable_path();
                runtime.validate_program(&java)?;
                let prepared = self
                    .build
                    .prepare_until(&self.op, &self.root, &java, &self.base, None, &cancelled)?;
                if cancelled() || self.mods.as_ref().is_some_and(|mods| !mods.valid()) {
                    return Err(refused());
                }
                inventory.revalidate(&workers).map_err(|_| refused())?;
                self.publish(&prepared)
            })
            .await
            .map_err(|_| refused())?
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::with_published_delivery;
    use super::*;

    #[test]
    fn every_generation_of_modules_names_one_client() {
        let of = |backend, paths: &[&'static str]| {
            Modules::of(backend, &paths.iter().copied().collect())
        };
        const CONFIG: &str = "libraries/de/oceanlabs/mcp/mcp_config/1/mcp_config-1.zip";
        const OFFICIAL: &str = "libraries/de/oceanlabs/mcp/mcp_config/1/mcp_config-1-srg2off.jar";
        const SRG: &str = "libraries/net/minecraft/client/1/client-1-srg.jar";
        const EXTRA: &str = "libraries/net/minecraft/client/1/client-1-extra.jar";
        const FORGE: &str = "libraries/net/minecraftforge/forge/1/forge-1-client.jar";
        const FORGE_OWN: &str = "libraries/net/minecraftforge/forge/1/forge-1-universal.jar";
        const CORE: &str = "libraries/net/minecraftforge/fmlcore/1/fmlcore-1.jar";
        const NEO: &str = "libraries/net/neoforged/neoforge/1/neoforge-1-client.jar";
        const NEO_OWN: &str = "libraries/net/neoforged/neoforge/1/neoforge-1-universal.jar";
        const WHOLE: &str =
            "libraries/net/neoforged/minecraft-client-patched/1/minecraft-client-patched-1.jar";
        let forge = [CONFIG, SRG, EXTRA, FORGE, FORGE_OWN, CORE];
        assert_eq!(
            of(Backend::Forge, &forge).unwrap(),
            Modules {
                srg: Some(CONFIG),
                client: SRG,
                patches: Some(FORGE),
                libraries: vec![FORGE_OWN, EXTRA, CORE],
            }
        );
        let named = |client, libraries| Modules {
            srg: None,
            client,
            patches: None,
            libraries,
        };
        assert_eq!(
            of(Backend::Forge, &[CONFIG, OFFICIAL, FORGE, FORGE_OWN, CORE]).unwrap(),
            named(FORGE, vec![FORGE_OWN, CORE])
        );
        assert_eq!(
            of(Backend::Neoforge, &[NEO, NEO_OWN, SRG, EXTRA]).unwrap(),
            Modules {
                patches: Some(NEO),
                ..named(SRG, vec![NEO_OWN, EXTRA])
            }
        );
        assert_eq!(
            of(Backend::Neoforge, &[WHOLE, NEO_OWN]).unwrap(),
            named(WHOLE, vec![NEO_OWN])
        );
        let other = "libraries/net/minecraftforge/forge/2/forge-2-client.jar";
        assert!(of(Backend::Forge, &[&forge[..], &[other]].concat()).is_err());
        assert!(of(Backend::Forge, &forge[..4]).is_err());
    }

    #[test]
    fn only_a_published_match_avoids_background_preparation() {
        with_published_delivery(|root, op, prepared, stock, build, base| {
            let storage = Arc::new(MetadataStore::in_memory().unwrap());
            storage.migrate(&[MIGRATION]).unwrap();
            let lookup = |key| {
                Job {
                    build: build.clone(),
                    key: [key; 32],
                    base: base.clone(),
                    root: root.into(),
                    op: op.clone(),
                    mods: None,
                    storage: storage.clone(),
                }
                .resolve()
                .unwrap()
            };
            let cold = lookup(1);
            assert!(cold.ready.is_none() && !cold.changed);
            cold.job.unwrap().publish(prepared).unwrap();
            assert!(lookup(2).ready.is_none());
            let warm = lookup(1);
            assert!(warm.job.is_none());
            let ready = warm.ready.unwrap();
            let selection = ready.admit(op, root, stock).unwrap();
            assert_eq!(select(Some(&selection), stock).backend, "vanilla");
            drop(selection);
            std::fs::write(&prepared.artifact.path, b"tampered").unwrap();
            let changed = lookup(1);
            assert!(changed.changed && changed.ready.is_none() && changed.job.is_some());
        });
    }

    #[test]
    fn a_delivery_leaves_with_the_last_instance_that_used_it() {
        with_published_delivery(|root, op, prepared, stock, build, base| {
            let storage = Arc::new(MetadataStore::in_memory().unwrap());
            storage.migrate(&[MIGRATION, USES]).unwrap();
            let compiled = root.join("compiled");
            let left = || {
                let names = std::fs::read_dir(&compiled).unwrap();
                let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
                names.collect::<BTreeSet<_>>()
            };
            let all = left();
            assert_eq!(all.len(), 2);
            let sweep = || {
                forget_unclaimed(&storage).unwrap();
                let needed = needed(&storage, op, &build.compiler.sha256).unwrap();
                op.sweep_published(|name| needed.contains(name)).unwrap();
            };
            let job = |key| Job {
                build: build.clone(),
                key: [key; 32],
                base: base.clone(),
                root: root.into(),
                op: op.clone(),
                mods: None,
                storage: storage.clone(),
            };
            job(1).publish(prepared).unwrap();
            put_receipt(&storage, &[9; 32], &ANSWERS[1]).unwrap();
            let users = [InstanceId::new(), InstanceId::new()];
            for user in &users {
                job(1).resolve().unwrap().claim(&storage, user).unwrap();
            }
            forget(&storage, &users[0]).unwrap();
            sweep();
            assert_eq!(left(), all);

            // The second one changed its mods. A game still runs with the files.
            let ready = job(1).resolve().unwrap().ready.unwrap();
            let selection = ready.admit(op, root, stock).unwrap();
            job(2).publish(prepared).unwrap();
            job(2)
                .resolve()
                .unwrap()
                .claim(&storage, &users[1])
                .unwrap();
            sweep();
            assert_eq!(left(), all);
            assert_eq!(receipt(&storage, &[1; 32]).unwrap(), None);
            forget(&storage, &users[1]).unwrap();
            sweep();
            assert_eq!(left(), all);
            assert_eq!(select(Some(&selection), stock).backend, "vanilla");
            drop(selection);
            sweep();
            assert_eq!(left(), BTreeSet::new());
            assert_eq!(receipt(&storage, &[9; 32]).unwrap(), Some(ANSWERS[1]));

            // A launch that was found just before gets no missing file.
            assert!(ready.admit(op, root, stock).is_none());
            job(1).publish(prepared).unwrap();
            let again = job(1).resolve().unwrap();
            assert!(again.ready.is_none() && again.job.is_some());
        });
    }

    #[test]
    fn a_receipt_of_another_compiler_keeps_nothing() {
        with_published_delivery(|_, op, prepared, _, build, _| {
            let storage = MetadataStore::in_memory().unwrap();
            storage.migrate(&[MIGRATION, USES]).unwrap();
            let pin = hex::decode(prepared.receipt()).unwrap();
            put_receipt(&storage, &[1; 32], &pin).unwrap();
            let names = |compiler| needed(&storage, op, compiler).unwrap();
            let record = format!("{}.json", prepared.receipt());
            assert!(names(&build.compiler.sha256).contains(&record));
            assert_eq!(names("later"), BTreeSet::from(["later.jar".to_owned()]));
        });
    }
}
