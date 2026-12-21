//! Only an admitted installation supplies paths. The metadata store retains
//! a digest of a completed receipt, never commands, executable paths or jars.
use super::*;
use crate::{
    files::{PortableName, ScopedDirectory},
    install::artifacts::{InstalledVersionReceipt, InventoryEvidence},
    instances::model::Instance,
    runtime::discovery::{RuntimeDiscovery, SelectedRuntime},
    storage::{MetadataStore, Migration, StorageError, rusqlite::OptionalExtension},
    tasks::{CancellationToken, TaskOwner},
};
use axial_minecraft::{ManagedRuntimeLaunchReceipt, VersionBundleReadGuard, rules::Environment};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use std::collections::BTreeSet;

const COMPILER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compiler.jar"));
const DIGEST: &str = include_str!("../../../../../runtime/compiler.sha256");

pub(crate) const MIGRATION: Migration = Migration {
    id: "runtime_receipts.v1",
    sql: "CREATE TABLE runtime_receipts (
        inputs BLOB NOT NULL UNIQUE CHECK(length(inputs)=32),
        receipt BLOB NOT NULL CHECK(length(receipt)=32)
    ) STRICT;",
};

#[derive(Clone)]
pub(crate) struct ModSet {
    game: ScopedDirectory,
    digest: [u8; 32],
}

impl ModSet {
    pub(super) fn observe(game: &ScopedDirectory) -> io::Result<Self> {
        let name = PortableName::new_exact("mods").map_err(|_| refused())?;
        let mut digest = Sha256::new();
        match game.open_directory(&name) {
            Ok(dir) => {
                let revision = dir.revision()?;
                let listing = dir.entries(1024)?;
                if listing.state() != axial_fs::DirectoryListingState::Complete {
                    return Err(refused());
                }
                let mut entries = listing.into_entries();
                entries.sort_unstable_by(|a, b| a.name().cmp(b.name()));
                for entry in entries {
                    if entry.kind() != axial_fs::EntryKind::File {
                        return Err(refused());
                    }
                    let name = entry.utf8_name().ok_or_else(refused)?;
                    let leaf = PortableName::new_exact(name).map_err(|_| refused())?;
                    digest.update((name.len() as u64).to_le_bytes());
                    digest.update(name.as_bytes());
                    digest.update(dir.open_file(&leaf)?.revision()?.observation().witness()?);
                }
                dir.validate_revision(&revision)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(Self {
            game: game.clone(),
            digest: digest.finalize().into(),
        })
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
            ("neoforge", "cpw.mods.bootstraplauncher.BootstrapLauncher") => Backend::Neoforge,
            ("forge", "cpw.mods.bootstraplauncher.BootstrapLauncher") => Backend::Forge,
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
        let find = |prefix: &str, suffix: &str| {
            let path = unique(
                installed_paths
                    .iter()
                    .copied()
                    .filter(|p| p.starts_with(prefix) && p.ends_with(suffix)),
            )?;
            Ok::<_, io::Error>(input(root.join(path)))
        };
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
                // This backend requires the module-layer ModLauncher service.
                if request.java < 17 {
                    return Err(refused());
                }
                let prefix = if backend == Backend::Forge {
                    request.namespace = "srg".into();
                    request.mappings =
                        Some(find("libraries/de/oceanlabs/mcp/mcp_config/", ".zip")?);
                    "libraries/net/minecraftforge/forge/"
                } else {
                    "libraries/net/neoforged/neoforge/"
                };
                request.client = find("libraries/net/minecraft/client/", "-srg.jar")?;
                request.patches.push(find(prefix, "-client.jar")?);
                loader_libraries.push(find(prefix, "-universal.jar")?);
                loader_libraries.push(find("libraries/net/minecraft/client/", "-extra.jar")?);
                if backend == Backend::Forge {
                    for module in [
                        "fmlcore",
                        "javafmllanguage",
                        "lowcodelanguage",
                        "mclanguage",
                    ] {
                        loader_libraries.push(find(
                            &format!("libraries/net/minecraftforge/{module}/"),
                            ".jar",
                        )?);
                    }
                }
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
        let compiler = output(root, DIGEST.trim().into(), "jar");
        Ok(Self {
            backend,
            signed,
            request,
            loader_libraries,
            compiler,
        })
    }
}

struct Job {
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
}

impl Offer {
    pub(crate) async fn lookup(
        storage: Option<&Arc<MetadataStore>>,
        instance: &Instance,
        game: &ScopedDirectory,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
        native: Option<SelectedRuntime>,
    ) -> Option<Self> {
        if COMPILER.is_empty() {
            return None;
        }
        let storage = storage?.clone();
        let mut build = Build::discover(instance, installed, root, env).ok()?;
        let mut base = installed.version().clone();
        base.id.clone_from(&instance.minecraft_version);
        let id = instance.version_id.clone();
        let root = root.to_owned();
        let game = game.clone();
        let op = op.clone();
        tokio::task::spawn_blocking(move || {
            let platform = native.and_then(|runtime| {
                Platform::bind(
                    runtime,
                    &base,
                    &root,
                    &op,
                    &mut build.request.libraries,
                    &build.signed,
                )
            });
            let mods = if build.backend == Backend::Vanilla {
                None
            } else {
                Some(ModSet::observe(&game).ok()?)
            };
            let mut digest = Sha256::new();
            digest.update(
                serde_json::to_vec(&(
                    id,
                    build.backend,
                    &base.id,
                    build.request.java,
                    &base.downloads,
                    mods.as_ref().map(|m| m.digest),
                ))
                .ok()?,
            );
            // Bind ordered classpath and loader supplements before assigning any
            // digest from the receipt, whose evidence is sorted by path.
            for file in build.inputs() {
                let path = file.relative(&root).ok()?;
                digest.update(path.as_str().as_bytes());
                digest.update([0]);
            }
            let key: [u8; 32] = digest.finalize().into();
            let job = Job {
                build,
                key,
                base,
                root,
                op,
                mods,
                storage,
            };
            job.resolve(platform)
        })
        .await
        .ok()?
    }

    pub(crate) fn schedule(
        self,
        tasks: &TaskOwner,
        gate: &Arc<tokio::sync::Semaphore>,
        installed: &mut InstalledVersionReceipt,
        runtime: &ManagedRuntimeLaunchReceipt,
        runtimes: &RuntimeDiscovery,
    ) -> &'static str {
        let Some(job) = self.job else {
            return "incompatible";
        };
        let Ok(slot) = gate.clone().try_acquire_owned() else {
            return "busy";
        };
        let Ok(inventory) = installed.retain_inventory() else {
            return "unavailable";
        };
        let runtime = runtime.clone();
        let runtimes = runtimes.clone();
        if tasks
            .try_spawn(slot, move |cancel| async move {
                let result = job.prepare(inventory, runtime, runtimes, cancel).await;
                tracing::debug!(prepared = result.is_ok(), "Runtime preparation settled");
            })
            .is_err()
        {
            return "unavailable";
        }
        if self.changed { "changed" } else { "preparing" }
    }
}

impl Job {
    fn resolve(self, platform: Option<Platform>) -> Option<Offer> {
        let pin = self
            .storage
            .read::<_, StorageError>(|db| {
                Ok(db
                    .query_row(
                        "SELECT receipt FROM runtime_receipts WHERE inputs=?1",
                        [self.key.as_slice()],
                        |row| row.get::<_, [u8; 32]>(0),
                    )
                    .optional()?)
            })
            .ok()?;
        if let Some(pin) = pin
            && let Ok(mut prepared) =
                self.build
                    .prepare(&self.op, &self.root, Path::new(""), &self.base, Some(pin))
        {
            if platform.is_some() && !Platform::compatible(prepared.java, prepared.window_icon) {
                return None;
            }
            prepared.platform = platform.map(Arc::new);
            prepared.mods = self.mods;
            return Some(Offer {
                ready: Some(Arc::new(prepared)),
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
        self.storage
            .transaction::<_, StorageError>(|tx| {
                if tx.execute(
                    "INSERT OR REPLACE INTO runtime_receipts(inputs,receipt) VALUES (?1,?2)",
                    (self.key.as_slice(), pin),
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

    async fn prepare(
        self: Box<Self>,
        inventory: Arc<InventoryEvidence>,
        runtime: ManagedRuntimeLaunchReceipt,
        runtimes: RuntimeDiscovery,
        cancel: CancellationToken,
    ) -> io::Result<()> {
        let work = process_physical_work();
        // Compilation is optional. Do not compete with the launch that found
        // this miss, or keep a game or shutdown alive to finish it.
        while work.activity().count != 0 {
            tokio::select! {
                () = cancel.cancelled() => return Err(refused()),
                () = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
        if cancel.is_cancelled() || work.under_pressure() {
            return Err(refused());
        }
        let runtime = if self.build.request.java >= 17 {
            runtime
        } else {
            runtimes.compiler_host(&cancel).await.ok_or_else(refused)?
        };
        if cancel.is_cancelled() || work.activity().count != 0 || work.under_pressure() {
            return Err(refused());
        }
        let admission = work
            .try_admit(PhysicalWorkRequest::background(
                PhysicalIoClass::Heavy,
                192 << 20,
            ))
            .map_err(|_| refused())?;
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
                let cancelled = || {
                    cancel.is_cancelled() || physical.is_cancelled() || work.activity().count != 0
                };
                if cancelled() {
                    return Err(refused());
                }
                let _guard = VersionBundleReadGuard::acquire(&self.op).map_err(|_| refused())?;
                inventory.revalidate(&workers).map_err(|_| refused())?;
                if let Some(bytes) = mapping {
                    self.op.publish_client_mappings(&bytes)?;
                }
                self.op.publish_compiler_input(COMPILER)?;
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
                .resolve(None)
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
}
