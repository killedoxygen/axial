//! The CurseForge app. Every instance describes itself in one file.

use super::{
    Found, Launcher, Problem, Settings, Version, clean_loader_version, outside::Outside,
    settings::split_memory,
};
use axial_fs::EntryKind;
use axial_minecraft::LoaderComponentId;
use serde::Deserialize;
use std::io;

pub(super) const DESCRIPTION: &str = "minecraftinstance.json";
/// Files of large packs list every mod with all its versions.
const DESCRIPTION_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn is_instance(folder: &Outside) -> bool {
    folder.has_file(DESCRIPTION)
}

pub(super) fn instances(folder: &Outside) -> io::Result<Vec<Found>> {
    Ok(folder
        .names(EntryKind::Directory)?
        .iter()
        .filter_map(|name| folder.folder(name).ok())
        .filter(is_instance)
        .map(|folder| instance(&folder))
        .collect())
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
}

#[derive(Deserialize)]
struct ModLoader {
    #[serde(alias = "Name")]
    name: Option<String>,
    #[serde(rename = "minecraftVersion", alias = "MinecraftVersion")]
    minecraft: Option<String>,
}

pub(super) fn instance(folder: &Outside) -> Found {
    let mut found = Found::new(
        Launcher::CurseForge,
        folder.folder_name(),
        folder.path().to_owned(),
    );
    let Ok(description) = folder.json::<Description>(DESCRIPTION, DESCRIPTION_LIMIT) else {
        found.version = Version::Unknown(Problem::Damaged);
        return found;
    };
    if let Some(name) = description.name.filter(|name| !name.trim().is_empty()) {
        found.name = name;
    }
    found.last_played = description
        .last_played
        .as_deref()
        .and_then(crate::timestamp::parse)
        // The app writes year 1 for an instance that was never played.
        .filter(|played| played.year() > 1970)
        .map(crate::timestamp::rfc3339);
    let mut settings = Settings::default();
    split_memory(
        description.java_args_override.as_deref().unwrap_or(""),
        &mut settings,
    );
    if description.is_memory_override {
        settings.set_memory(description.allocated_memory, None);
    }
    found.settings = settings;
    found.version = version(description.game_version, description.base_mod_loader)
        .unwrap_or_else(Version::Unknown);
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
        return Version::known(minecraft, None);
    };
    let (kind, version) = name.split_once('-').ok_or(Problem::Damaged)?;
    let component = match kind.to_ascii_lowercase().as_str() {
        "forge" => LoaderComponentId::Forge,
        "neoforge" => LoaderComponentId::NeoForge,
        "fabric" => LoaderComponentId::Fabric,
        "quilt" => LoaderComponentId::Quilt,
        _ => return Err(Problem::Loader(kind.to_owned())),
    };
    let version = clean_loader_version(version, &minecraft);
    Version::known(minecraft, Some((component, version)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_names_of_every_generation_are_understood() {
        for (minecraft, name, component, expected) in [
            (
                "1.16.5",
                "forge-36.2.22",
                LoaderComponentId::Forge,
                "36.2.22",
            ),
            (
                "1.20.1",
                "neoforge-1.20.1-47.1.106",
                LoaderComponentId::NeoForge,
                "47.1.106",
            ),
            (
                "1.21.1",
                "neoforge-21.1.266",
                LoaderComponentId::NeoForge,
                "21.1.266",
            ),
            (
                "1.21.1",
                "fabric-0.16.9-1.21.1",
                LoaderComponentId::Fabric,
                "0.16.9",
            ),
            (
                "1.20.1",
                "quilt-0.26.0-beta.1-1.20.1",
                LoaderComponentId::Quilt,
                "0.26.0-beta.1",
            ),
        ] {
            let read = version(
                Some(minecraft.into()),
                Some(ModLoader {
                    name: Some(name.into()),
                    minecraft: None,
                }),
            );
            assert_eq!(
                read,
                Ok(Version::Known {
                    minecraft: minecraft.into(),
                    loader: Some((component, expected.into()))
                }),
                "{name}"
            );
        }
        assert_eq!(
            version(Some("1.21.1".into()), None),
            Ok(Version::Known {
                minecraft: "1.21.1".into(),
                loader: None
            })
        );
    }
}
