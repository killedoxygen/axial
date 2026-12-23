//! The official Minecraft Launcher. Its installations are lines in one file;
//! unless they name a folder of their own, all of them share one game folder.

use super::{
    Found, Launcher, Problem, Settings, Shared, Version, clean_loader_version,
    outside::Outside,
    settings::{split_memory, window},
    world,
};
use axial_fs::EntryKind;
use axial_minecraft::LoaderComponentId;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The Microsoft Store version of the launcher writes the second file.
const PROFILES: [&str; 2] = [
    "launcher_profiles.json",
    "launcher_profiles_microsoft_store.json",
];
const PROFILES_LIMIT: u64 = 16 * 1024 * 1024;
const VERSION_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_PROFILES: usize = 512;

pub(super) fn is_root(folder: &Outside) -> bool {
    PROFILES.iter().any(|name| folder.has_file(name))
}

/// Older files also hold sign-ins. Only the installations are decoded.
#[derive(Deserialize)]
struct Profiles {
    profiles: BTreeMap<String, Profile>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    last_used: Option<String>,
    last_version_id: Option<String>,
    game_dir: Option<String>,
    java_args: Option<String>,
    resolution: Option<Resolution>,
}

#[derive(Clone, Deserialize)]
struct Resolution {
    width: Option<i64>,
    height: Option<i64>,
}

/// Installations that have been played or at least installed. `own` opens the
/// folder of an installation that has one.
pub(super) fn instances(root: &Outside, own: impl Fn(&Path) -> Option<Outside>) -> Vec<Found> {
    let mut profiles = BTreeMap::new();
    for name in PROFILES {
        if let Ok(read) = root.json::<Profiles>(name, PROFILES_LIMIT) {
            for (id, profile) in read.profiles.into_iter().take(MAX_PROFILES) {
                let newer = profiles.get(&id).is_none_or(|known: &Profile| {
                    known.last_used.as_deref() < profile.last_used.as_deref()
                });
                if newer {
                    profiles.insert(id, profile);
                }
            }
        }
    }
    let versions = root.folder("versions").ok();
    let mut found = Vec::new();
    for profile in profiles.into_values() {
        let Some(version_id) = version_id(&profile, versions.as_ref()) else {
            continue;
        };
        // The launcher lists versions that were never installed as well.
        let Some(version) = versions
            .as_ref()
            .and_then(|versions| versions.folder(&version_id).ok())
        else {
            continue;
        };
        found.push(instance(root, profile, &version_id, &version, &own));
    }
    share_out(root, &mut found);
    found
}

fn version_id(profile: &Profile, versions: Option<&Outside>) -> Option<String> {
    let id = profile.last_version_id.as_deref()?;
    let latest = match id {
        "latest-release" => |latest: Latest| latest.release,
        "latest-snapshot" => |latest: Latest| latest.snapshot,
        _ => return Some(id.to_owned()),
    };
    #[derive(Deserialize)]
    struct Manifest {
        latest: Latest,
    }
    #[derive(Deserialize)]
    struct Latest {
        release: String,
        snapshot: String,
    }
    versions?
        .json::<Manifest>("version_manifest_v2.json", VERSION_LIMIT)
        .ok()
        .map(|manifest| latest(manifest.latest))
}

fn instance(
    root: &Outside,
    profile: Profile,
    version_id: &str,
    version: &Outside,
    own: &impl Fn(&Path) -> Option<Outside>,
) -> Found {
    let name = profile
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| {
            match profile.kind.as_deref() {
                Some("latest-release") => "Latest release",
                Some("latest-snapshot") => "Latest snapshot",
                _ => version_id,
            }
            .to_owned()
        });
    let separate = profile
        .game_dir
        .map(PathBuf::from)
        .filter(|folder| folder != root.path());
    let folder = match &separate {
        Some(folder) => own(folder),
        None => Some(root.clone()),
    };
    let mut found = Found::new(
        Launcher::Minecraft,
        name,
        folder.as_ref().unwrap_or(root).path().to_owned(),
    );
    found.shared = separate.is_none().then(Shared::default);
    found.version = if folder.is_none() {
        Version::Unknown(Problem::NoGameFolder)
    } else {
        describe(version_id, version).unwrap_or_else(Version::Unknown)
    };
    found.last_played = profile
        .last_used
        .as_deref()
        .and_then(crate::timestamp::parse)
        .filter(|used| used.year() > 1970)
        .map(crate::timestamp::rfc3339);
    let mut settings = Settings::default();
    // The launcher writes its own defaults into this field; only memory and
    // arguments that differ from them are the player's choice.
    split_memory(
        &without_defaults(profile.java_args.as_deref().unwrap_or("")),
        &mut settings,
    );
    if let Some(resolution) = profile.resolution {
        window(resolution.width, resolution.height, &mut settings);
    }
    found.settings = settings;
    found
}

/// The arguments the launcher fills in when a player opens the field.
fn without_defaults(arguments: &str) -> String {
    const DEFAULTS: [&str; 7] = [
        "-Xmx2G",
        "-XX:+UnlockExperimentalVMOptions",
        "-XX:+UseG1GC",
        "-XX:G1NewSizePercent=20",
        "-XX:G1ReservePercent=20",
        "-XX:MaxGCPauseMillis=50",
        "-XX:G1HeapRegionSize=32M",
    ];
    let words = arguments.split_whitespace().collect::<Vec<_>>();
    // An edited list stays whole: its parts may depend on each other.
    let edited = words
        .iter()
        .any(|word| !DEFAULTS.contains(word) && !word.starts_with("-Xm"));
    if edited {
        return arguments.to_owned();
    }
    words
        .into_iter()
        .filter(|word| word.starts_with("-Xm") && *word != DEFAULTS[0])
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionFile {
    inherits_from: Option<String>,
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    arguments: Arguments,
}

#[derive(Deserialize)]
struct Library {
    #[serde(default)]
    name: String,
}

#[derive(Default, Deserialize)]
struct Arguments {
    #[serde(default)]
    game: Vec<serde_json::Value>,
}

/// Reads the version from the file its installer wrote, not from its name:
/// anyone can rename a version.
fn describe(id: &str, folder: &Outside) -> Result<Version, Problem> {
    let file: VersionFile = folder
        .json(&format!("{id}.json"), VERSION_LIMIT)
        .map_err(|_| Problem::Damaged)?;
    let Some(minecraft) = file.inherits_from.clone() else {
        return Version::known(id.to_owned(), None);
    };
    let loader = loader(&file, &minecraft).ok_or_else(|| {
        let optifine = file
            .libraries
            .iter()
            .any(|library| library.name.starts_with("optifine:"));
        Problem::Loader(if optifine { "OptiFine" } else { id }.to_owned())
    })?;
    Version::known(minecraft, Some(loader))
}

fn loader(file: &VersionFile, minecraft: &str) -> Option<(LoaderComponentId, String)> {
    let library = |group: &str| {
        file.libraries.iter().find_map(|library| {
            library
                .name
                .strip_prefix(group)?
                .strip_prefix(':')?
                .split(['@', ':'])
                .next()
                .map(|version| clean_loader_version(version, minecraft))
        })
    };
    let argument = |name: &str| {
        let words = file.arguments.game.iter().map(|word| word.as_str());
        words
            .clone()
            .zip(words.skip(1))
            .find(|(word, _)| *word == Some(name))
            .and_then(|(_, value)| value.map(str::to_owned))
    };
    if let Some(version) = library("net.fabricmc:fabric-loader") {
        return Some((LoaderComponentId::Fabric, version));
    }
    if let Some(version) = library("org.quiltmc:quilt-loader") {
        return Some((LoaderComponentId::Quilt, version));
    }
    if let Some(version) = argument("--fml.neoForgeVersion") {
        return Some((LoaderComponentId::NeoForge, version));
    }
    let forge = argument("--fml.forgeVersion").or_else(|| {
        library("net.minecraftforge:fmlloader").or_else(|| library("net.minecraftforge:forge"))
    })?;
    // NeoForge for 1.20.1 still used Forge's names.
    let component = if library("net.neoforged.fancymodloader:loader").is_some() {
        LoaderComponentId::NeoForge
    } else {
        LoaderComponentId::Forge
    };
    Some((component, forge))
}

/// Decides which installation brings which part of the shared folder along, so
/// that picking several of them does not copy everything several times.
fn share_out(root: &Outside, found: &mut [Found]) {
    let sharing = found
        .iter()
        .enumerate()
        .filter(|(_, found)| found.shared.is_some())
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let Some(&main) = sharing
        .iter()
        .max_by(|a, b| found[**a].last_played.cmp(&found[**b].last_played))
    else {
        return;
    };
    let worlds = root
        .folder("saves")
        .and_then(|saves| Ok((saves.names(EntryKind::Directory)?, saves)));
    if let Ok((names, saves)) = worlds {
        for name in names {
            let played = saves
                .folder(&name)
                .ok()
                .and_then(|world| world::version(&world));
            let owner = sharing
                .iter()
                .copied()
                .filter(|index| {
                    matches!(&found[*index].version, Version::Known { minecraft, .. }
                        if Some(minecraft) == played.as_ref())
                })
                .max_by(|a, b| found[*a].last_played.cmp(&found[*b].last_played))
                .unwrap_or(main);
            shared(&mut found[owner]).worlds.push(name);
        }
    }
    shared(&mut found[main]).rest = true;
}

fn shared(found: &mut Found) -> &mut Shared {
    found
        .shared
        .as_mut()
        .expect("only sharing installations are chosen")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: serde_json::Value) -> Option<(LoaderComponentId, String)> {
        let file: VersionFile = serde_json::from_value(json).unwrap();
        let minecraft = file.inherits_from.clone().unwrap();
        loader(&file, &minecraft)
    }

    /// Names and arguments as the real installers write them.
    #[test]
    fn loaders_are_read_from_what_their_installers_write() {
        use LoaderComponentId::{Fabric, Forge, NeoForge, Quilt};
        let library = |name: &str| serde_json::json!([{ "name": name }]);
        for (minecraft, libraries, game, expected) in [
            (
                "1.21.1",
                library("net.fabricmc:fabric-loader:0.16.5"),
                serde_json::json!([]),
                (Fabric, "0.16.5"),
            ),
            (
                "1.21.1",
                library("org.quiltmc:quilt-loader:0.26.4"),
                serde_json::json!([]),
                (Quilt, "0.26.4"),
            ),
            (
                "1.21.1",
                library("net.neoforged.fancymodloader:loader:4.0.29@jar"),
                serde_json::json!([
                    "--fml.neoForgeVersion",
                    "21.1.72",
                    "--fml.mcVersion",
                    "1.21.1"
                ]),
                (NeoForge, "21.1.72"),
            ),
            (
                "1.20.1",
                library("net.neoforged.fancymodloader:loader:47.2.2"),
                serde_json::json!([
                    "--launchTarget",
                    "forgeclient",
                    "--fml.forgeVersion",
                    "47.1.106"
                ]),
                (NeoForge, "47.1.106"),
            ),
            (
                "1.20.1",
                library("net.minecraftforge:fmlloader:1.20.1-47.2.0"),
                serde_json::json!(["--fml.forgeVersion", "47.2.0"]),
                (Forge, "47.2.0"),
            ),
            (
                "1.12.2",
                library("net.minecraftforge:forge:1.12.2-14.23.5.2860"),
                serde_json::json!([]),
                (Forge, "14.23.5.2860"),
            ),
            (
                "1.7.10",
                library("net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"),
                serde_json::json!([]),
                (Forge, "10.13.4.1614"),
            ),
        ] {
            let file = serde_json::json!({
                "inheritsFrom": minecraft, "libraries": libraries, "arguments": {"game": game}
            });
            assert_eq!(read(file), Some((expected.0, expected.1.to_owned())));
        }
    }

    #[test]
    fn the_launchers_own_java_defaults_are_not_a_choice() {
        let defaults = "-Xmx2G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M";
        assert_eq!(without_defaults(defaults), "");
        assert_eq!(
            without_defaults(&defaults.replace("-Xmx2G", "-Xmx6G")),
            "-Xmx6G"
        );
        assert_eq!(without_defaults("-Xmx2G -XX:+UseZGC"), "-Xmx2G -XX:+UseZGC");
    }
}
