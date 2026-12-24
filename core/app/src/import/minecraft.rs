//! The folder of the official Minecraft Launcher, `.minecraft`. Many launchers
//! use the same one or lay theirs out in the same way: versions lie next to
//! each other and share one game folder, unless one has a folder of its own.

use super::{
    Found, Launcher, Problem, Shared, described,
    notes::Notes,
    outside::Outside,
    settings::{java_arguments, memory},
    version_file::VersionFile,
    world,
};
use axial_fs::EntryKind;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

/// The Microsoft Store version of the launcher writes the second file. Older
/// ones also hold sign-ins, but only the installations are decoded.
const PROFILES: [&str; 2] = [
    "launcher_profiles.json",
    "launcher_profiles_microsoft_store.json",
];
const MAX_PROFILES: usize = 512;

/// A version that is installed: its name, its folder and what starts it.
struct Installed {
    id: String,
    folder: Outside,
    file: VersionFile,
}

/// Everything that can be played here, when this is such a folder.
pub(super) fn instances(root: &Outside, expected: Launcher) -> Option<Vec<Found>> {
    let is_root = root.has_folder("versions") || PROFILES.iter().any(|name| root.has_file(name));
    is_root.then(|| read_all(root, expected))
}

fn read_all(root: &Outside, expected: Launcher) -> Vec<Found> {
    let versions = root.folder("versions");
    let folders = versions.as_ref().ok().and_then(|all| all.folders().ok());
    let installed = folders
        .unwrap_or_default()
        .into_iter()
        .filter_map(|folder| {
            let id = folder.folder_name();
            let file = folder.json(&format!("{id}.json")).ok()?;
            Some(Installed { id, folder, file })
        });
    let installed = installed.collect::<Vec<_>>();
    let latest = versions.map(|versions| versions.notes("version_manifest_v2.json"));
    let latest = latest.unwrap_or_default().below("latest");
    let (official, other) = owners(root, expected);

    // Whether something is listed even when no world was played with it.
    let mut found: Vec<(Found, bool)> = Vec::new();
    let mut listed = HashSet::new();
    for profile in profiles(root).into_values() {
        let id = profile.text("lastVersionId").and_then(|id| match &*id {
            "latest-release" => latest.text("release"),
            "latest-snapshot" => latest.text("snapshot"),
            _ => Some(id),
        });
        // The launcher lists versions that were never installed as well.
        let version = installed.iter().find(|one| Some(&one.id) == id.as_ref());
        if let Some(version) = version {
            listed.insert(&version.id);
            found.push((installation(root, official, &profile, version), true));
        }
    }
    // Other launchers have no such list: there every version is an instance.
    let bases = installed.iter().map(|version| &version.file.inherits_from);
    let bases = bases.flatten().collect::<HashSet<_>>();
    let complete = !found.is_empty();
    for version in &installed {
        let one = alone(root, other, version);
        if one.shared.is_none() || !listed.contains(&version.id) {
            let sure = one.shared.is_none() || !complete && !bases.contains(&version.id);
            found.push((one, sure));
        }
    }
    // Legacy Launcher can play every version, or every family of them, in a
    // folder of its own.
    let own = root.folder("home").and_then(|home| home.folders());
    for folder in own.unwrap_or_default() {
        let Some(mut one) = described::game(&folder, other) else {
            continue;
        };
        if let Some(version) = installed.iter().find(|version| version.id == one.name) {
            one.starts(&version.file);
        }
        found.push((one, true));
    }
    // Some launchers keep their versions elsewhere and play in this folder.
    if found.iter().all(|(found, _)| found.shared.is_none())
        && let Some(mut rest) = described::game(root, Launcher::Folder)
        && rest.version.is_ok()
    {
        rest.name = "Minecraft".into();
        rest.shared = Some(Shared::default());
        found.push((rest, false));
    }
    share_out(root, &mut found);
    found.retain(|(found, sure)| *sure || found.shared != Some(Shared::default()));
    found.into_iter().map(|(found, _)| found).collect()
}

fn profiles(root: &Outside) -> BTreeMap<String, Notes> {
    let mut newest = BTreeMap::<String, Notes>::new();
    for name in PROFILES {
        let profiles: BTreeMap<_, Notes> = root.notes(name).get("profiles").unwrap_or_default();
        for (id, profile) in profiles.into_iter().take(MAX_PROFILES) {
            let known = newest.entry(id).or_default();
            if known.text("lastUsed") <= profile.text("lastUsed") {
                *known = profile;
            }
        }
    }
    newest
}

/// Which launcher keeps the list of installations, and which one the versions
/// outside of it belong to, by what each leaves in the folder.
fn owners(root: &Outside, expected: Launcher) -> (Launcher, Launcher) {
    let files = root.names(EntryKind::File).unwrap_or_default();
    let left = |name: &str| files.iter().any(|file| file.starts_with(name));
    let other = if left("tlauncher_profiles") {
        Launcher::Legacy
    } else if left("TlauncherProfiles") {
        Launcher::Tlauncher
    } else if root.has_folder("sklauncher") {
        Launcher::Sklauncher
    } else {
        expected
    };
    let official = [
        "launcher_accounts",
        "launcher_settings",
        "launcher_ui_state",
    ];
    if official.into_iter().any(left) {
        (Launcher::Minecraft, other)
    } else {
        (other, other)
    }
}

fn installation(root: &Outside, launcher: Launcher, profile: &Notes, version: &Installed) -> Found {
    let name = profile.text("name").unwrap_or_else(|| {
        match profile.text("type").as_deref() {
            Some("latest-release") => "Latest release",
            Some("latest-snapshot") => "Latest snapshot",
            _ => &version.id,
        }
        .to_owned()
    });
    let separate = profile.text("gameDir");
    let separate = separate.map(|folder| root.elsewhere(Path::new(&folder)));
    let folder = match &separate {
        Some(Ok(folder)) => folder,
        _ => root,
    };
    let mut found = Found::new(launcher, Some(name), folder);
    found.starts(&version.file);
    if matches!(separate, Some(Err(_))) {
        found.version = Err(Problem::NoGameFolder);
    } else if folder.path() == root.path() {
        found.shared = Some(Shared::default());
    }
    found.last_played = profile.date("lastUsed");
    // The launcher writes its own defaults into this field; only memory and
    // arguments that differ from them are the player's choice.
    let java = without_defaults(&profile.arguments("javaArgs"));
    java_arguments(&mut found.settings, &java);
    found.window(&profile.below("resolution"), "width", "height");
    found
}

/// A version as an instance. It may have a game folder of its own, which is
/// then the folder of the version itself.
fn alone(root: &Outside, other: Launcher, version: &Installed) -> Found {
    let Installed { id, folder, file } = version;
    let pcl = folder.folder("PCL").ok();
    let hmcl = folder.folder(".hmcl").and_then(|own| own.folder("config"));
    let hmcl_before = folder.notes("hmclversion.cfg");
    let launcher = if pcl.is_some() {
        Launcher::Pcl
    } else if !file.patches.is_empty() {
        Launcher::Hmcl
    } else if folder.has_file("TLauncherAdditional.json") {
        Launcher::Tlauncher
    } else {
        other
    };
    let mut own = ["saves", "mods", "config"].iter();
    let own = own.any(|name| folder.has_folder(name)) || folder.has_file("options.txt");
    let mut found = Found::new(launcher, Some(id.clone()), if own { folder } else { root });
    found.starts(file);
    found.shared = (!own).then(Shared::default);
    let logo = || pcl.as_ref()?.picture("Logo.png");
    found.picture = folder.picture("icon.png").or_else(logo);
    // Only what the player chose for this version counts.
    if hmcl_before.get("usesGlobal") == Some(false) {
        hmcl_settings(&mut found, &hmcl_before, "javaArgs");
    } else if let Ok(hmcl) = hmcl {
        let settings = hmcl.notes("instance-game-settings.json");
        let chosen: Vec<String> = settings.get("overrideProperties").unwrap_or_default();
        hmcl_settings(&mut found, &settings.only(&chosen), "jvmOptions");
    }
    if let Some(setup) = pcl.and_then(|pcl| pcl.text("Setup.ini").ok()) {
        pcl_settings(&mut found, &setup);
    }
    found
}

fn hmcl_settings(found: &mut Found, notes: &Notes, java: &str) {
    found.java(notes, java);
    found.memory(notes, "maxMemory", "minMemory");
    found.window(notes, "width", "height");
}

/// Lines like `VersionRamType:1`.
fn pcl_settings(found: &mut Found, setup: &str) {
    let value = |name: &str| {
        let mut lines = setup.lines();
        lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
    };
    let java = value("VersionAdvanceJvm").unwrap_or_default();
    java_arguments(&mut found.settings, java);
    if value("VersionRamType") == Some("1")
        && let Some(step) = value("VersionRamCustom").and_then(|step| step.parse::<f64>().ok())
    {
        // The slider moves in larger steps the further it goes.
        let gigabytes = match step {
            ..=12.0 => step * 0.1 + 0.3,
            ..=25.0 => (step - 12.0) * 0.5 + 1.5,
            ..=33.0 => step - 17.0,
            _ => (step - 33.0) * 2.0 + 16.0,
        };
        memory(&mut found.settings, Some((gigabytes * 1024.0) as i64), None);
    }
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
    let changed = arguments.split_whitespace();
    let changed = changed.filter(|word| !DEFAULTS.contains(word));
    let changed = changed.collect::<Vec<_>>();
    if changed.iter().all(|word| word.starts_with("-Xm")) {
        return changed.join(" ");
    }
    // An edited list stays whole: its parts may depend on each other.
    arguments.to_owned()
}

/// Decides which installation brings which part of the shared folder along, so
/// that picking several of them does not copy everything several times.
fn share_out(root: &Outside, found: &mut [(Found, bool)]) {
    let found = found.iter_mut().map(|(found, _)| found);
    let mut sharing = found
        .filter(|found| found.shared.is_some())
        .collect::<Vec<_>>();
    let mut left_over = Vec::new();
    for (name, world) in world::all(root) {
        let owner = sharing
            .iter_mut()
            .filter_map(|found| {
                let version = found.version.as_ref().ok()?;
                let same = Some(&version.minecraft) == world.version.as_ref();
                let modded = version.loader.is_some() == world.modded;
                same.then(|| ((modded, found.last_played.clone()), found))
            })
            .max_by(|(a, _), (b, _)| a.cmp(b));
        if let Some((_, found)) = owner {
            found.last_played = found.last_played.take().max(world.last_played);
            found.shared.get_or_insert_default().worlds.push(name);
        } else {
            left_over.push(name);
        }
    }
    // Everything else goes with the one that was played last.
    let last = sharing
        .into_iter()
        .max_by(|a, b| a.last_played.cmp(&b.last_played));
    if let Some(found) = last {
        let shared = found.shared.get_or_insert_default();
        shared.worlds.extend(left_over);
        shared.rest = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
