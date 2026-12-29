//! Launchers that describe every instance in a file of its own, and game
//! folders that nobody describes.

use super::{
    Found, Launcher, Loader, Note, Problem, named_loader, notes::Notes, outside::Outside,
    settings::window, version_file::VersionFile, world,
};
use axial_fs::EntryKind;
use std::{
    fs::File,
    io::{ErrorKind, Read},
};

type Reader = fn(&Outside, &Notes) -> Option<Found>;
/// A reader answers nothing when another launcher wrote the file.
const READERS: [(&str, Reader); 8] = [
    ("minecraftinstance.json", curseforge),
    ("instance.json", atlauncher),
    ("instance.json", gdlauncher),
    ("instance.json", ftb),
    ("instance.json", xmcl),
    ("info_v1.json", pandora),
    ("details.json", quantum),
    ("config.json", older_gdlauncher),
];

/// The instance that a launcher describes in this folder. A damaged
/// description counts for the launcher that is expected here.
pub(super) fn instance(folder: &Outside, expected: Launcher) -> Option<Found> {
    if let Some(found) = technic(folder) {
        return Some(found);
    }
    let files = folder.names(EntryKind::File).ok()?;
    let mut damaged = false;
    for (file, read) in READERS {
        if !files.iter().any(|name| name == file) {
            continue;
        }
        match folder.json(file).map(|notes| read(folder, &notes)) {
            Ok(Some(found)) => return Some(found),
            Ok(None) => {}
            // Any program may have a file with that name.
            Err(_) => damaged |= file != "config.json",
        }
    }
    damaged.then(|| Found::new(expected, None, folder))
}

/// The same folder is the game folder of CurseForge.
fn curseforge(folder: &Outside, notes: &Notes) -> Option<Found> {
    let mut found = Found::new(Launcher::Curseforge, notes.text("name"), folder);
    let loader = notes.below("baseModLoader");
    let minecraft = loader.text("minecraftVersion");
    let minecraft = minecraft.or_else(|| notes.text("gameVersion"));
    // Before 2020 these names began with a capital.
    let name = loader.text("name").or_else(|| loader.text("Name"));
    let loader = name.map(|name| named_loader(&name, minecraft.as_deref().unwrap_or("")));
    found.uses(minecraft, loader);
    found.last_played = notes.date("lastPlayed");
    // The path is complete, but only a picture beside the instance is its own.
    found.picture = notes.text("profileImagePath").and_then(|path| {
        let name = path.rsplit(['/', '\\']).next()?;
        folder.folder("profileImage").ok()?.picture(name)
    });
    found.java(notes, "javaArgsOverride");
    if notes.get("isMemoryOverride") == Some(true) {
        found.memory(notes, "allocatedMemory", "");
    }
    Some(found)
}

fn atlauncher(folder: &Outside, notes: &Notes) -> Option<Found> {
    let own = notes.get::<Notes>("launcher")?;
    let mut found = Found::new(Launcher::Atlauncher, own.text("name"), folder);
    let loader = own.below("loaderVersion").loader("type", "version");
    found.uses(notes.text("id"), loader);
    found.last_played = own.date("lastPlayed");
    found.picture = folder.picture("instance.png");
    found.java(&own, "javaArguments");
    found.memory(&own, "maximumMemory", "");
    if own.get("enableCommands") != Some(false) {
        found.commands(&own, "preLaunchCommand postExitCommand wrapperCommand");
    }
    Some(found)
}

fn gdlauncher(folder: &Outside, notes: &Notes) -> Option<Found> {
    let game = notes.get::<Notes>("game_configuration")?;
    let mut found = Found::new(Launcher::Gdlauncher, notes.text("name"), folder);
    let version = game.below("version");
    let loaders: Vec<Notes> = version.get("modloaders").unwrap_or_default();
    let loader = loaders.first();
    let loader = loader.and_then(|loader| loader.loader("type", "version"));
    found.uses(version.text("release"), loader);
    found.last_played = notes.date("last_played");
    found.picture = notes.text("icon").and_then(|name| folder.picture(&name));
    found.java(&game, "extra_java_args");
    found.memory(&game.below("memory"), "max_mb", "min_mb");
    let size = game.text("game_resolution").unwrap_or_default();
    if let Some(size) = size.strip_prefix("custom:")
        && let Some((width, height)) = size.split_once('x')
    {
        window(&mut found.settings, width.parse().ok(), height.parse().ok());
    }
    found.commands(notes, "pre_launch_hook post_exit_hook wrapper_command");
    Some(found.plays_in(folder, &["instance"]))
}

/// GDLauncher before 2.0.
fn older_gdlauncher(folder: &Outside, notes: &Notes) -> Option<Found> {
    let loader = notes.get::<Notes>("loader")?;
    let mut found = Found::new(Launcher::Gdlauncher, None, folder);
    let minecraft = loader.text("mcVersion");
    found.uses(minecraft, loader.loader("loaderType", "loaderVersion"));
    found.last_played = notes.date("lastPlayed");
    let picture = notes.text("background");
    found.picture = picture.and_then(|name| folder.picture(&name));
    found.java(notes, "javaArgs");
    found.memory(notes, "javaMemory", "");
    found.window(&notes.below("resolution"), "width", "height");
    Some(found)
}

/// The FTB App writes a window size and the pack's Java arguments everywhere,
/// so neither is the player's choice.
fn ftb(folder: &Outside, notes: &Notes) -> Option<Found> {
    let minecraft = notes.text("mcVersion")?;
    let mut found = Found::new(Launcher::Ftb, notes.text("name"), folder);
    let loader = notes.text("modLoader");
    let loader = loader.map(|name| named_loader(&name, &minecraft));
    found.uses(Some(minecraft), loader);
    found.last_played = notes.date("lastPlayed");
    found.picture = folder.picture("folder.jpg");
    found.memory(notes, "memory", "");
    Some(found)
}

fn xmcl(folder: &Outside, notes: &Notes) -> Option<Found> {
    let runtime = notes.get::<Notes>("runtime")?;
    if notes.text("edition").is_some_and(|name| name != "java") {
        return None;
    }
    let mut found = Found::new(Launcher::Xmcl, notes.text("name"), folder);
    let loader = [
        ("neoForged", "neoforge"),
        ("forge", "forge"),
        ("fabricLoader", "fabric"),
        ("quiltLoader", "quilt"),
        ("optifine", "optifine"),
        ("labyMod", "LabyMod"),
    ]
    .into_iter()
    .find_map(|(key, name)| Some((name.to_owned(), runtime.text(key)?)));
    found.uses(runtime.text("minecraft"), loader);
    let played = notes.date("lastPlayedDate");
    found.last_played = played.or_else(|| notes.date("lastAccessDate"));
    found.java(notes, "vmOptions");
    found.memory(notes, "maxMemory", "minMemory");
    found.window(&notes.below("resolution"), "width", "height");
    found.commands(notes, "preExecuteCommand prependCommand");
    Some(found)
}

fn quantum(folder: &Outside, notes: &Notes) -> Option<Found> {
    let config = folder.notes("config.json");
    let mut found = Found::new(Launcher::Quantum, None, folder);
    let version = config.below("mod_type_info").text("version");
    let loader = config.text("mod_type");
    let loader = loader.map(|name| (name, version.unwrap_or_default()));
    found.uses(notes.text("id"), loader);
    found.java(&config, "java_args");
    // What it writes when the player chose nothing.
    if config.number("ram_in_mb") != Some(2048) {
        found.memory(&config, "ram_in_mb", "");
    }
    let own = config.below("global_settings");
    found.window(&own, "window_width", "window_height");
    Some(found.plays_in(folder, &[".minecraft"]))
}

fn pandora(folder: &Outside, notes: &Notes) -> Option<Found> {
    let mut found = Found::new(Launcher::Pandora, None, folder);
    let loader = notes.loader("loader", "preferred_loader_version");
    found.uses(notes.text("minecraft_version"), loader);
    found.last_played = folder.notes("stats_v1.json").date("last_played_unix_ms");
    found.picture = folder.picture("icon.png");
    let switched_on = |name: &str| {
        let own = notes.below(name);
        let on = own.get("enabled") == Some(true);
        if on { own } else { Notes::default() }
    };
    found.java(&switched_on("jvm_flags"), "flags");
    found.memory(&switched_on("memory"), "max", "min");
    if switched_on("wrapper_command").get("enabled") == Some(true) {
        found.notes.push(Note::StartCommands);
    }
    Some(found.plays_in(folder, &[".minecraft"]))
}

/// The launcher keeps a pack's title and picture apart from it, under the
/// name of its folder.
fn technic(folder: &Outside) -> Option<Found> {
    let file: VersionFile = folder.folder("bin").ok()?.json("version.json").ok()?;
    let pack = format!("../../assets/packs/{}", folder.folder_name());
    let pack = folder.elsewhere(&folder.path().join(pack)).ok();
    let title = pack.as_ref().map(|pack| pack.notes("cache.json"));
    let title = title.and_then(|notes| notes.text("displayName"));
    let mut found = Found::new(Launcher::Technic, title, folder);
    found.starts(&file);
    found.picture = pack.and_then(|pack| pack.picture("icon.png"));
    Some(found)
}

/// A game folder without a launcher's description. The game leaves traces in
/// it: a loader writes its own version and the game's early in the log, and a
/// world names the version it was last played with. If they speak of a loader
/// without naming it, the version stays unknown: a world with mods loses their
/// blocks when it opens without them.
pub(super) fn game(folder: &Outside, launcher: Launcher) -> Option<Found> {
    let mods = folder.folder("mods").ok();
    let played = mods.is_some() || folder.has_folder("saves") || folder.has_file("options.txt");
    let mut found = played.then(|| Found::new(launcher, None, folder))?;
    let worlds = world::all(folder).into_iter().map(|(_, world)| world);
    let last = worlds.max_by(|a, b| a.last_played.cmp(&b.last_played));
    let last = last.unwrap_or_default();
    found.last_played = last.last_played;
    let mods = mods.and_then(|mods| mods.names(EntryKind::File).ok());
    let mut mods = mods.unwrap_or_default().into_iter();
    let log = start_of_log(folder);
    let is_modded = match log.as_deref() {
        Some("") => last.modded,
        Some(log) => has_loader(log),
        None => true,
    } || mods.any(|name| name.ends_with(".jar"));
    let (minecraft, loader) = match log.as_deref().and_then(versions_in) {
        Some((minecraft, loader)) => (Some(minecraft), Some(loader)),
        None => (last.version.filter(|_| !is_modded), None),
    };
    found.uses(minecraft, loader);
    found.version = found.version.map_err(|_| Problem::Unknown);
    Some(found)
}

/// Empty without a log, and nothing if it cannot be read.
fn start_of_log(folder: &Outside) -> Option<String> {
    let log = folder.folder("logs");
    let log = match log.and_then(|logs| logs.file("latest.log")) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(String::new()),
        log => log.ok()?,
    };
    let mut start = Vec::new();
    let mut reader = File::open(log).ok()?.take(1 << 20);
    reader.read_to_end(&mut start).ok()?;
    Some(String::from_utf8_lossy(&start).into_owned())
}

/// Whether a loader wrote this log, also if it is cut off before the versions.
fn has_loader(log: &str) -> bool {
    const MARKS: [&str; 7] = [
        "fabricloader",
        "fabric loader",
        "quilt loader",
        "modlauncher",
        "fancymodloader",
        ".fml.",
        "[fml]",
    ];
    let log = log.to_lowercase();
    MARKS.iter().any(|mark| log.contains(mark))
}

/// The versions that a loader writes early in the log.
fn versions_in(log: &str) -> Option<(String, Loader)> {
    const MARKS: [(&str, &str, &str); 7] = [
        ("fabric", "Loading Minecraft ", " with Fabric Loader "),
        ("quilt", "Loading Minecraft ", " with Quilt Loader "),
        ("neoforge", "--fml.mcVersion, ", "--fml.neoForgeVersion, "),
        ("neoforge", "\t\tMinecraft ", "\t\tNeoForge "),
        ("forge", "--fml.mcVersion, ", "--fml.forgeVersion, "),
        ("forge", ", for MC ", "Forge mod loading, version "),
        ("forge", " for Minecraft ", "MinecraftForge v"),
    ];
    let after = |mark: &str| {
        let (_, rest) = log.split_once(mark)?;
        let word = rest.split([' ', ',', ']', '\r', '\n']).next()?;
        Some(word.to_owned())
    };
    MARKS.iter().find_map(|(name, minecraft, version)| {
        Some((after(minecraft)?, ((*name).to_owned(), after(version)?)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_names_of_every_launcher_and_generation_are_understood() {
        for (minecraft, name, loader, version) in [
            ("1.16.5", "forge-36.2.22", "forge", "36.2.22"),
            ("1.20.1", "neoforge-1.20.1-47.1.106", "neoforge", "47.1.106"),
            ("1.21.1", "neoforge-21.1.266", "neoforge", "21.1.266"),
            ("1.21.1", "fabric-0.16.9-1.21.1", "fabric", "0.16.9"),
            (
                "1.20.1",
                "quilt-0.26.0-beta.1-1.20.1",
                "quilt",
                "0.26.0-beta.1",
            ),
            ("1.21.1", "fabric-loader-1.21.1-0.16.5", "fabric", "0.16.5"),
            ("1.20.1", "1.20.1-forge-47.3.0", "forge", "47.3.0"),
            ("1.16.5", "1.16.5-forge1.16.5-36.2.39", "forge", "36.2.39"),
        ] {
            let expected = (loader.to_owned(), version.to_owned());
            assert_eq!(named_loader(name, minecraft), expected, "{name}");
        }
    }

    #[test]
    fn the_log_names_the_versions() {
        for (log, minecraft, name, version) in [
            (
                "[10:00:00] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.5\n",
                "1.21.1",
                "fabric",
                "0.16.5",
            ),
            (
                "[main/INFO] [cpw.mods.modlauncher.Launcher/MODLAUNCHER]: ModLauncher running: args [--version, 1.20.1-forge-47.2.0, --accessToken, ????????, --launchTarget, forgeclient, --fml.forgeVersion, 47.2.0, --fml.mcVersion, 1.20.1, --fml.forgeGroup, net.minecraftforge]",
                "1.20.1",
                "forge",
                "47.2.0",
            ),
            (
                "[modloading-worker-0/INFO]: Forge mod loading, version 66.1.13, for MC 26.3 with MCP 20260918.230105\n",
                "26.3",
                "forge",
                "66.1.13",
            ),
            (
                "     Mod List:\n\t\tName Version (Mod Id)\n\n\t\tMinecraft 26.3 (minecraft)\n\t\tNeoForge 26.3.0.119 (neoforge)\n",
                "26.3",
                "neoforge",
                "26.3.0.119",
            ),
            (
                "[main/INFO]: Forge Mod Loader version 7.99.40.1614 for Minecraft 1.7.10 loading\n[Client thread/INFO]: MinecraftForge v10.13.4.1614 Initialized\n",
                "1.7.10",
                "forge",
                "10.13.4.1614",
            ),
        ] {
            let expected = (minecraft.to_owned(), (name.to_owned(), version.to_owned()));
            assert_eq!(versions_in(log), Some(expected));
        }
        assert_eq!(
            versions_in("[Client thread/INFO]: Setting user: Someone"),
            None
        );
    }
}
