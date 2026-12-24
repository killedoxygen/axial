//! The CurseForge app. Every instance describes itself in one file.

use super::{
    Found, Launcher, Problem, Version, component,
    outside::Outside,
    played,
    settings::{java_arguments, memory},
};
use serde::Deserialize;

const DESCRIPTION: &str = "minecraftinstance.json";
/// Files of large packs list every mod with all its versions.
const DESCRIPTION_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn is_instance(folder: &Outside) -> bool {
    folder.has_file(DESCRIPTION)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Description {
    name: Option<String>,
    game_version: Option<String>,
    base_mod_loader: Option<ModLoader>,
    last_played: Option<String>,
    #[serde(default)]
    is_memory_override: bool,
    allocated_memory: Option<i64>,
    java_args_override: Option<String>,
    profile_image_path: Option<String>,
}

#[derive(Deserialize)]
struct ModLoader {
    #[serde(alias = "Name")]
    name: Option<String>,
    #[serde(rename = "minecraftVersion", alias = "MinecraftVersion")]
    minecraft: Option<String>,
}

pub(super) fn instance(folder: &Outside) -> Found {
    let description = folder.json::<Description>(DESCRIPTION, DESCRIPTION_LIMIT);
    let name = description
        .as_ref()
        .ok()
        .and_then(|description| description.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| folder.folder_name());
    let mut found = Found::new(Launcher::CurseForge, &name, folder.path());
    let Ok(description) = description else {
        return found;
    };
    found.last_played = played(description.last_played.as_deref());
    // The path is complete, but only a picture beside the instance is its own.
    found.picture = description.profile_image_path.and_then(|path| {
        let name = path.rsplit(['/', '\\']).next()?;
        folder.folder("profileImage").ok()?.picture(name)
    });
    java_arguments(
        &mut found.settings,
        description.java_args_override.as_deref().unwrap_or(""),
    );
    if description.is_memory_override {
        memory(&mut found.settings, description.allocated_memory, None);
    }
    found.version = version(description.game_version, description.base_mod_loader);
    found
}

fn version(minecraft: Option<String>, loader: Option<ModLoader>) -> Result<Version, Problem> {
    let minecraft = loader
        .as_ref()
        .and_then(|loader| loader.minecraft.clone())
        .filter(|version| !version.is_empty())
        .or(minecraft)
        .ok_or(Problem::Damaged)?;
    let Some(name) = loader.and_then(|loader| loader.name) else {
        return Version::new(minecraft, None);
    };
    let (kind, version) = name.split_once('-').ok_or(Problem::Damaged)?;
    Version::new(minecraft, Some((component(kind)?, version)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axial_minecraft::LoaderComponentId::{Fabric, Forge, NeoForge, Quilt};

    #[test]
    fn loader_names_of_every_generation_are_understood() {
        for (minecraft, name, component, expected) in [
            ("1.16.5", "forge-36.2.22", Forge, "36.2.22"),
            ("1.20.1", "neoforge-1.20.1-47.1.106", NeoForge, "47.1.106"),
            ("1.21.1", "neoforge-21.1.266", NeoForge, "21.1.266"),
            ("1.21.1", "fabric-0.16.9-1.21.1", Fabric, "0.16.9"),
            (
                "1.20.1",
                "quilt-0.26.0-beta.1-1.20.1",
                Quilt,
                "0.26.0-beta.1",
            ),
        ] {
            let loader = ModLoader {
                name: Some(name.into()),
                minecraft: None,
            };
            let read = version(Some(minecraft.into()), Some(loader)).unwrap();
            assert_eq!(read.minecraft, minecraft);
            assert_eq!(read.loader, Some((component, expected.into())), "{name}");
        }
        let plain = version(Some("1.21.1".into()), None).unwrap();
        assert_eq!(plain.loader, None);
    }
}
