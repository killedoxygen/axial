//! Which files of an installation the compiler needs, and which delivery fits it.

use super::{build::Build, receipts::Slot, refused};
use crate::{
    install::artifacts::InstalledVersionReceipt, instances::model::Instance, launch::compiler,
    storage::MetadataStore,
};
use axial_minecraft::{
    VersionJson, managed_path::ManagedLibraryOperation, portable_path::PortableRelativePath,
    rules::Environment,
};
use sha2::Digest;
use std::{collections::BTreeSet, io, path::Path, sync::Arc};

const MAX_INPUTS: usize = 512;

/// Whether the installation is a release as its publisher made it.
fn is_original(instance: &Instance, version: &VersionJson) -> bool {
    let starts = match version.main_class.as_str() {
        "net.minecraft.client.main.Main" => true,
        "net.minecraft.launchwrapper.Launch" => {
            version.downloads.client_mappings.is_none()
                && version
                    .libraries
                    .iter()
                    .any(|library| library.name.starts_with("net.minecraft:launchwrapper:"))
        }
        _ => false,
    };
    starts
        && version.kind == "release"
        && version.id == instance.minecraft_version
        && version.id == instance.version_id
}

impl Build {
    pub(super) fn discover(
        storage: &Arc<MetadataStore>,
        instance: &Instance,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
    ) -> io::Result<Self> {
        let version = installed.version();
        let game = instance.minecraft_version.as_str();
        if !is_original(instance, version) {
            return Err(refused());
        }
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
        if libraries.is_empty() || libraries.len() > MAX_INPUTS {
            return Err(refused());
        }
        let slot = |result| {
            let key = compiler::key(result, installed, None);
            Slot::new(storage, key.finalize().into())
        };
        Ok(Self {
            op: op.clone(),
            root: root.to_owned(),
            java,
            client: installed.client_jar().to_owned(),
            published: version.downloads.client.clone().ok_or_else(refused)?,
            libraries,
            slot: slot("delivery"),
            failure: slot("failed delivery"),
        })
    }
}
