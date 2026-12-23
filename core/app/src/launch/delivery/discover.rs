//! Which files of an installation the compiler needs, and which delivery fits it.

use super::{Backend, build::Build, receipts::Slot, refused};
use crate::{
    install::artifacts::InstalledVersionReceipt,
    instances::model::Instance,
    launch::{compiler, mods::ModSet},
    storage::MetadataStore,
};
use axial_minecraft::{
    VersionJson, launch::maven_to_path, managed_path::ManagedLibraryOperation,
    portable_path::PortableRelativePath, rules::Environment,
};
use sha2::Digest;
use std::{collections::BTreeSet, io, path::Path, sync::Arc};

const MAX_INPUTS: usize = 512;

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
        let loader = if backend == Backend::Forge {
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
            client,
            patches,
            libraries,
        })
    }
}

fn backend(instance: &Instance, version: &VersionJson) -> io::Result<Backend> {
    let backend = match (instance.loader_key.as_str(), version.main_class.as_str()) {
        ("vanilla", "net.minecraft.client.main.Main") => Backend::Vanilla,
        ("vanilla", "net.minecraft.launchwrapper.Launch")
            if version.downloads.client_mappings.is_none()
                && version
                    .libraries
                    .iter()
                    .any(|library| library.name.starts_with("net.minecraft:launchwrapper:")) =>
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
    let game = instance.minecraft_version.as_str();
    let complete = match backend {
        Backend::Vanilla => version.id == game,
        _ => version.materialized && version.inherits_from == game,
    };
    (complete && version.kind == "release" && version.id == instance.version_id)
        .then_some(backend)
        .ok_or_else(refused)
}

impl Build {
    pub(super) fn discover(
        storage: &Arc<MetadataStore>,
        instance: &Instance,
        mods: Option<ModSet>,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
    ) -> io::Result<Self> {
        let version = installed.version();
        let game = instance.minecraft_version.as_str();
        let backend = backend(instance, version)?;
        let java = u32::try_from(version.java_for(game).major_version).map_err(|_| refused())?;
        if !(8..=25).contains(&java) {
            return Err(refused());
        }
        let installed_paths: BTreeSet<_> = installed.library_paths().collect();
        let mut libraries = Vec::new();
        for library in axial_minecraft::resolve_libraries(version, root, env) {
            let path = library.abs_path.strip_prefix(root).ok();
            let path = path.and_then(|path| PortableRelativePath::from_path(path).ok());
            if !path.is_some_and(|path| installed_paths.contains(path.as_str())) {
                return Err(refused());
            }
            if !libraries.contains(&library.abs_path) {
                libraries.push(library.abs_path);
            }
        }
        if libraries.is_empty() {
            return Err(refused());
        }
        let signed = installed.client_jar().to_owned();
        let slot = |result, mods| {
            let key = compiler::key(result, installed, mods);
            Slot::new(storage, key.finalize().into())
        };
        let mut build = Self {
            op: op.clone(),
            root: root.to_owned(),
            backend,
            java,
            published: version.downloads.client.clone().ok_or_else(refused)?,
            client: signed.clone(),
            signed,
            patches: Vec::new(),
            libraries,
            loader_libraries: Vec::new(),
            mappings: None,
            slot: slot("delivery", None),
            failure: slot("failed delivery", mods.as_ref()),
        };
        match backend {
            Backend::Vanilla => {}
            Backend::Fabric | Backend::Quilt => {
                let names = maven_to_path(&format!("net.fabricmc:intermediary:{game}"));
                let names = root.join("libraries").join(names);
                // The game has its own names since 26.1.
                if build.libraries.contains(&names) {
                    build.mappings = Some(names);
                } else if version.downloads.client_mappings.is_some()
                    || installed_paths
                        .iter()
                        .any(|path| path.starts_with("libraries/net/fabricmc/intermediary/"))
                {
                    return Err(refused());
                }
            }
            Backend::Forge | Backend::Neoforge => {
                // The adapters for these loaders need modules.
                if java < 16 {
                    return Err(refused());
                }
                let modules = Modules::of(backend, &installed_paths)?;
                let file = |path: &str| root.join(path);
                build.client = file(modules.client);
                build.patches.extend(modules.patches.map(file));
                build
                    .loader_libraries
                    .extend(modules.libraries.into_iter().map(file));
            }
        }
        if build.libraries.len() + build.loader_libraries.len() > MAX_INPUTS {
            return Err(refused());
        }
        Ok(build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_generation_of_modules_names_one_client() {
        let of = |backend, paths: &[&'static str]| {
            Modules::of(backend, &paths.iter().copied().collect())
        };
        const SRG: &str = "libraries/net/minecraft/client/1/client-1-srg.jar";
        const EXTRA: &str = "libraries/net/minecraft/client/1/client-1-extra.jar";
        const FORGE: &str = "libraries/net/minecraftforge/forge/1/forge-1-client.jar";
        const FORGE_OWN: &str = "libraries/net/minecraftforge/forge/1/forge-1-universal.jar";
        const CORE: &str = "libraries/net/minecraftforge/fmlcore/1/fmlcore-1.jar";
        const NEO: &str = "libraries/net/neoforged/neoforge/1/neoforge-1-client.jar";
        const NEO_OWN: &str = "libraries/net/neoforged/neoforge/1/neoforge-1-universal.jar";
        const WHOLE: &str =
            "libraries/net/neoforged/minecraft-client-patched/1/minecraft-client-patched-1.jar";
        let forge = [SRG, EXTRA, FORGE, FORGE_OWN, CORE];
        assert_eq!(
            of(Backend::Forge, &forge).unwrap(),
            Modules {
                client: SRG,
                patches: Some(FORGE),
                libraries: vec![FORGE_OWN, EXTRA, CORE],
            }
        );
        let named = |client, libraries| Modules {
            client,
            patches: None,
            libraries,
        };
        assert_eq!(
            of(Backend::Forge, &[FORGE, FORGE_OWN, CORE]).unwrap(),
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
        assert!(of(Backend::Forge, &forge[..3]).is_err());
    }
}
