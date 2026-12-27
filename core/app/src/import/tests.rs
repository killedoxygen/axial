use super::{
    outside::Outside,
    places::{UserFolders, chosen, known, search},
    *,
};
use crate::{
    content::{
        catalog::ContentService,
        install::tests::metadata_provider,
        provenance::{ContentManifest, MANIFEST_FILE},
    },
    guard::{Guard, tests::bad},
    instances::{
        create::InstanceService,
        create::tests::{create, payload_path},
        setup::readiness_tests::ready_fixture,
    },
    launch::mods::ModSet,
    tasks::CancellationToken,
    testing::Fixture,
};
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path, time::Duration};

/// A home folder with every launcher, on Linux because its paths need no
/// particular host.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap())
    }

    fn with_every_launcher() -> Self {
        let home = Self::new();
        home.prism();
        home.modrinth();
        home.official();
        home.describing();
        home.sharing();
        home
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn json(&self, path: &str, value: serde_json::Value) {
        self.write(path, value.to_string());
    }

    fn world(&self, path: &str, version: &str, modded: bool) {
        let mut bytes = Vec::new();
        let mut gzip = flate2::write::GzEncoder::new(&mut bytes, flate2::Compression::fast());
        gzip.write_all(&world::tests::level(version, modded))
            .unwrap();
        gzip.finish().unwrap();
        self.write(&format!("{path}/level.dat"), bytes);
        self.write(&format!("{path}/region/r.0.0.mca"), [7; 9000]);
        self.write(&format!("{path}/session.lock"), "\u{2603}");
    }

    fn prism_instance(&self, folder: &str, settings: &str, components: &[(&str, &str)]) -> String {
        let instance = format!("data/PrismLauncher/instances/{folder}");
        self.write(
            &format!("{instance}/instance.cfg"),
            format!("[General]\nConfigVersion=1.3\n{settings}"),
        );
        let components = components
            .iter()
            .map(|(uid, version)| json!({ "uid": uid, "version": version }))
            .collect::<Vec<_>>();
        self.json(
            &format!("{instance}/mmc-pack.json"),
            json!({ "formatVersion": 1, "components": components }),
        );
        self.write(&format!("{instance}/minecraft/options.txt"), "fov:90");
        format!("{instance}/minecraft")
    }

    fn prism(&self) {
        self.write(
            "data/PrismLauncher/prismlauncher.cfg",
            "[General]\nConfigVersion=1.3\nInstanceDir=instances\n",
        );
        self.write("data/PrismLauncher/accounts.json", "SECRET");
        self.write("data/PrismLauncher/icons/island.png", "\u{89}PNG");
        let game = self.prism_instance(
            "Skyblock",
            "name=Skyblock\niconKey=island\nlastLaunchTime=1764000000000\nOverrideMemory=true\nMaxMemAlloc=4096\nMinMemAlloc=512\nOverrideJavaArgs=true\nJvmArgs=-Xss2m -javaagent:x.jar\n",
            &[("org.lwjgl3", "3.3.3"), ("net.minecraft", "1.21.4")],
        );
        self.world(&format!("{game}/saves/Island"), "1.21.4", false);
        for (path, text) in [
            ("saves/notes.txt", "not a world"),
            ("mods/known.jar", "known"),
            ("mods/own.jar.disabled", "own"),
            ("mods/both.jar", "on"),
            ("mods/both.jar.disabled", "off"),
            ("config/deep/er/mod.toml", "a = 1"),
            ("servers.dat", "servers"),
            ("screenshots/one.png", "picture"),
            ("kubejs/start.js", "script"),
            ("logs/latest.log", "Setting user: SECRET"),
            ("config/ias.json", "SECRET"),
            (MANIFEST_FILE, "foreign"),
        ] {
            self.write(&format!("{game}/{path}"), text);
        }
        let lite = ("com.mumfrey.liteloader", "1.12.2-SNAPSHOT");
        self.prism_instance("Old", "name=Lite\n", &[("net.minecraft", "1.12.2"), lite]);
        self.prism_instance("Broken", "name=Broken\n", &[]);
        self.write("data/PrismLauncher/instances/Broken/mmc-pack.json", "{");
        self.write("data/PrismLauncher/instances/instgroups.json", "{}");
        // One of the launchers that began as a copy of it.
        self.write(
            "data/multimc/multimc.cfg",
            "InstanceDir=/nowhere\nAdditionalInstanceDirs=[\"mine\"]\n",
        );
        self.write("data/multimc/mine/Classic/instance.cfg", "name=Classic\n");
        self.write("data/multimc/mine/Classic/.minecraft/options.txt", "");
        self.json(
            "data/multimc/mine/Classic/mmc-pack.json",
            json!({ "components": [{ "uid": "net.minecraft", "version": "1.8.9" }] }),
        );
    }

    fn modrinth(&self) {
        self.write("data/ModrinthApp/profiles/Cozy/options.txt", "fov:80");
        drop(modrinth::tests::database(
            &self.path("data/ModrinthApp/app.db"),
            false,
        ));
    }

    fn official(&self) {
        self.json(
            ".minecraft/launcher_profiles.json",
            json!({
                "profiles": {
                    "a": { "type": "latest-release", "name": "", "lastVersionId": "latest-release",
                        "lastUsed": "2026-12-01T10:00:00.000Z" },
                    "b": { "type": "custom", "name": "fabric-loader-1.21.1", "lastVersionId": "fabric-loader-0.16.5-1.21.1",
                        "lastUsed": "2026-11-01T10:00:00.000Z" },
                    "c": { "type": "custom", "name": "Never installed", "lastVersionId": "1.8.9",
                        "lastUsed": "1970-01-01T00:00:00.000Z" },
                    "d": { "type": "custom", "name": "Own folder", "lastVersionId": "1.21.4",
                        "gameDir": self.path("elsewhere").to_str().unwrap(),
                        "lastUsed": "2026-10-01T10:00:00.000Z" },
                },
                "authenticationDatabase": { "x": { "accessToken": "SECRET" } },
            }),
        );
        self.write(".minecraft/launcher_accounts.json", "SECRET");
        self.json(
            ".minecraft/versions/version_manifest_v2.json",
            json!({ "latest": { "release": "1.21.4", "snapshot": "26w50a" }, "versions": [] }),
        );
        self.version(".minecraft", "1.21.4", json!({ "id": "1.21.4" }));
        // Installed by the profile below, which nobody plays by itself.
        self.version(".minecraft", "1.21.1", json!({ "id": "1.21.1" }));
        self.version(
            ".minecraft",
            "fabric-loader-0.16.5-1.21.1",
            json!({ "inheritsFrom": "1.21.1", "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.5" }] }),
        );
        self.world(".minecraft/saves/Plain", "1.21.4", false);
        self.world(".minecraft/saves/Modded", "1.21.1", true);
        self.write(".minecraft/mods/sodium.jar", "sodium");
        self.write(".minecraft/options.txt", "fov:70");
        self.write(".minecraft/screenshots/two.png", "picture");
        self.write("elsewhere/options.txt", "fov:60");
    }

    fn version(&self, root: &str, id: &str, file: serde_json::Value) {
        self.json(&format!("{root}/versions/{id}/{id}.json"), file);
    }

    /// Launchers that describe every instance in a file of its own.
    fn describing(&self) {
        let curseforge = "Documents/curseforge/minecraft/Instances/Create";
        let create = json!({
            "name": "Create Together", "gameVersion": "1.20.1",
            "baseModLoader": { "name": "forge-47.2.0", "minecraftVersion": "1.20.1" },
            "lastPlayed": "2026-11-01T10:00:00.123Z",
            "isMemoryOverride": true, "allocatedMemory": 8192, "javaArgsOverride": "",
        });
        self.write(
            &format!("{curseforge}/minecraftinstance.json"),
            format!("\u{feff}{create}"),
        );
        self.write(&format!("{curseforge}/mods/create.jar"), "create");
        for (path, description) in [
            (
                "data/atlauncher/instances/VaultHunters/instance.json",
                json!({ "id": "1.18.2", "libraries": [], "launcher": {
                    "name": "Vault Hunters", "loaderVersion": { "type": "Forge", "version": "40.2.9" },
                    "maximumMemory": 6144, "lastPlayed": 1_764_000_000_000_i64 } }),
            ),
            (
                "data/gdlauncher_carbon/data/instances/sky/instance.json",
                json!({ "_version": "1", "name": "All the Sky", "last_played": "2026-11-01T10:00:00Z",
                    "game_configuration": { "version": { "release": "1.21.1",
                        "modloaders": [{ "type": "Neoforge", "version": "21.1.77" }] },
                        "memory": { "min_mb": 1024, "max_mb": 7168 } } }),
            ),
            (
                "config/gdlauncher_next/instances/Before/config.json",
                json!({ "loader": { "loaderType": "fabric", "mcVersion": "1.19.2", "loaderVersion": "0.14.9" } }),
            ),
            (
                ".ftba/instances/c5f7/instance.json",
                json!({ "uuid": "c5f7", "name": "FTB Skies", "mcVersion": "1.20.1",
                    "modLoader": "1.20.1-forge-47.3.0", "memory": 8192, "width": 1720 }),
            ),
            (
                ".technic/modpacks/tekkit/bin/version.json",
                json!({ "id": "1.6.4", "jar": "1.6.4", "libraries": [
                    { "name": "net.minecraftforge:forge:1.6.4-9.11.1.1345" }] }),
            ),
            (
                ".technic/assets/packs/tekkit/cache.json",
                json!({ "displayName": "Tekkit", "minecraft": "1.6.4" }),
            ),
            (
                "moved xmcl/instances/one/instance.json",
                json!({ "name": "Quilted", "runtime": { "minecraft": "1.20.4", "quiltLoader": "0.24.0", "forge": "" },
                    "vmOptions": ["-Xss2m"], "resolution": { "width": 1280, "height": 720 } }),
            ),
            (
                "data/QuantumLauncher/instances/Speedrun/details.json",
                json!({ "id": "1.16.1", "type": "release" }),
            ),
            (
                "data/QuantumLauncher/instances/Speedrun/config.json",
                json!({ "mod_type": "Vanilla", "ram_in_mb": 2048 }),
            ),
            (
                "data/PandoraLauncher/instances/Newest/info_v1.json",
                json!({ "minecraft_version": "1.21.1", "loader": "Fabric" }),
            ),
        ] {
            self.json(path, description);
        }
        self.write(
            "config/xmcl/root",
            self.path("moved xmcl").to_str().unwrap(),
        );
        self.version("moved xmcl", "1.20.4", json!({ "id": "1.20.4" }));
        for path in [
            "data/gdlauncher_carbon/data/instances/sky/instance",
            "data/QuantumLauncher/instances/Speedrun/.minecraft",
            "data/PandoraLauncher/instances/Newest/.minecraft",
        ] {
            self.write(&format!("{path}/options.txt"), "");
        }
    }

    /// Launchers that lay out their folder like the official one, or leave no
    /// description at all.
    fn sharing(&self) {
        // TLauncher installs its packs in the official folder.
        let forge = json!({ "id": "Dragons", "jar": "1.12.2", "libraries": [
            { "name": "net.minecraftforge:forge:1.12.2-14.23.5.2860" }] });
        self.version(".minecraft", "Dragons", forge);
        self.json(
            ".minecraft/versions/Dragons/TLauncherAdditional.json",
            json!({}),
        );
        self.write(".minecraft/versions/Dragons/mods/dragons.jar", "dragons");
        // HMCL and PCL lie in any folder of their own.
        self.json(
            "data/hmcl/config/user-game-directories.json",
            json!({ "directories": [{ "path": self.path("games/hmcl") }] }),
        );
        let patches = json!([{ "id": "game", "version": "1.20.1" }, { "id": "fabric", "version": "0.15.11" }]);
        self.version(
            "games/hmcl",
            "Farm",
            json!({ "id": "Farm", "patches": patches }),
        );
        self.json(
            "games/hmcl/versions/Farm/hmclversion.cfg",
            json!({ "usesGlobal": false, "maxMemory": 5120, "javaArgs": "-Xss2m" }),
        );
        let clean = json!({ "id": "Clean", "clientVersion": "1.21.4", "libraries": [
            { "name": "optifine:OptiFine:1.21.4_HD_U_J3" }] });
        self.version("games/pcl/.minecraft", "Clean", clean);
        self.write(
            "games/pcl/.minecraft/versions/Clean/PCL/Setup.ini",
            "VersionAdvanceJvm:-Xss2m\nVersionRamType:1\nVersionRamCustom:20\n",
        );
        self.write("games/pcl/.minecraft/versions/Clean/options.txt", "");
        // Legacy Launcher can give a family of versions a folder of its own.
        let legacy = ".var/app/ch.tlaun.TL/data/game";
        self.write(&format!("{legacy}/tlauncher_profiles.json"), "SECRET");
        self.version(legacy, "1.21.4", json!({ "id": "1.21.4" }));
        self.world(
            &format!("{legacy}/home/Fabric-1.21/saves/Base"),
            "1.21.1",
            true,
        );
        self.write(&format!("{legacy}/home/Fabric-1.21/mods/a.jar"), "a");
        self.write(
            &format!("{legacy}/home/Fabric-1.21/logs/latest.log"),
            "[10:00:00] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.5\n",
        );
        self.world(".sklauncher/instances/Cave/saves/Deep", "1.21.4", false);
        self.write(".sklauncher/instances/Lost/mods/lost.jar", "lost");
    }

    fn places(&self) -> Vec<places::Place> {
        known(
            'l',
            &UserFolders {
                home: self.0.path().into(),
                data: self.path("data"),
                config: self.path("config"),
                local: self.path("data"),
                documents: self.path("Documents"),
            },
        )
    }

    /// Every path with its bytes and times.
    fn contents(&self) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
        fn visit(folder: &Path, seen: &mut BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let metadata = path.symlink_metadata().unwrap();
                let bytes = if metadata.is_file() {
                    std::fs::read(&path).unwrap()
                } else {
                    Vec::new()
                };
                seen.insert(path.clone(), (bytes, metadata.modified().unwrap()));
                if metadata.is_dir() {
                    visit(&path, seen);
                }
            }
        }
        let mut seen = BTreeMap::new();
        visit(self.0.path(), &mut seen);
        seen
    }
}

fn describe(found: &Found) -> String {
    let version = match &found.version {
        Ok(Version { minecraft, loader }) => match loader {
            None => minecraft.clone(),
            Some((component, version)) => {
                format!("{minecraft} {} {version}", component.short_key())
            }
        },
        Err(problem) => format!("{problem:?}"),
    };
    format!("{:?} | {} | {version}", found.launcher, found.name)
}

#[test]
fn every_launcher_is_found_and_nothing_in_it_changes() {
    let home = Home::with_every_launcher();
    let before = home.contents();
    let fixture = Fixture::new();
    let root = fixture.library.admit().unwrap();
    let (mut found, problems) = search(&root, &home.places(), &CancellationToken::new());
    found.sort_by_key(describe);
    assert_eq!(
        found.iter().map(describe).collect::<Vec<_>>(),
        [
            "Atlauncher | Vault Hunters | 1.18.2 forge 40.2.9",
            "Curseforge | Create Together | 1.20.1 forge 47.2.0",
            "Ftb | FTB Skies | 1.20.1 forge 47.3.0",
            "Gdlauncher | All the Sky | 1.21.1 neoforge 21.1.77",
            "Gdlauncher | Before | 1.19.2 fabric 0.14.9",
            "Hmcl | Farm | 1.20.1 fabric 0.15.11",
            "Legacy | 1.21.4 | 1.21.4",
            "Legacy | Fabric-1.21 | 1.21.1 fabric 0.16.5",
            "Minecraft | Latest release | 1.21.4",
            "Minecraft | Own folder | 1.21.4",
            "Minecraft | fabric-loader-1.21.1 | 1.21.1 fabric 0.16.5",
            "Modrinth | Cozy Farm | 1.21.1 fabric 0.16.9",
            "Modrinth | Gone | NoGameFolder",
            "Multimc | Classic | 1.8.9",
            "Pandora | Newest | 1.21.1 fabric ",
            "Prism | Broken | Damaged",
            "Prism | Lite | Loader(\"LiteLoader\")",
            "Prism | Skyblock | 1.21.4",
            "Quantum | Speedrun | 1.16.1",
            "Sklauncher | Cave | 1.21.4",
            "Sklauncher | Lost | Unknown",
            "Technic | Tekkit | 1.6.4 forge 9.11.1.1345",
            "Tlauncher | Dragons | 1.12.2 forge 14.23.5.2860",
            "Xmcl | Quilted | 1.20.4 quilt 0.24.0",
        ]
    );
    let named = |name: &str| found.iter().find(|found| found.name == name).unwrap();
    for (name, megabytes) in [
        ("Vault Hunters", 6144),
        ("Create Together", 8192),
        ("FTB Skies", 8192),
        ("All the Sky", 7168),
        ("Farm", 5120),
        ("Skyblock", 4096),
        ("Speedrun", 0),
    ] {
        assert_eq!(named(name).settings.max_memory_mb, megabytes, "{name}");
    }
    for name in ["Farm", "Quilted"] {
        assert_eq!(named(name).settings.extra_jvm_args, "-Xss2m", "{name}");
    }
    for (name, date) in [
        ("Vault Hunters", "2025-11-24T16:00:00+00:00"),
        ("Create Together", "2026-11-01T10:00:00.123+00:00"),
        ("Skyblock", "2025-11-24T16:00:00+00:00"),
        ("Cave", "2025-11-24T16:00:00+00:00"),
    ] {
        assert_eq!(named(name).last_played.as_deref(), Some(date), "{name}");
    }
    assert_eq!(named("Quilted").settings.window_width, 1280);
    assert_eq!(named("FTB Skies").settings.window_width, 0);
    // The shared folder is divided by who played a world.
    let shared = |worlds: &[&str], rest| {
        let worlds = worlds.iter().map(|world| (*world).to_owned()).collect();
        Some(Shared { worlds, rest })
    };
    assert_eq!(named("Latest release").shared, shared(&["Plain"], true));
    assert_eq!(
        named("fabric-loader-1.21.1").shared,
        shared(&["Modded"], false)
    );
    assert_eq!(
        named("Dragons").path,
        home.path(".minecraft/versions/Dragons")
    );
    assert_eq!(named("Own folder").path, home.path("elsewhere"));
    assert_eq!(
        named("Skyblock").picture,
        Some(home.path("data/PrismLauncher/icons/island.png"))
    );
    assert!(problems.is_empty());
    assert_eq!(home.contents(), before);
}

#[test]
fn the_player_may_point_at_a_launcher_its_instances_or_one_of_them() {
    let home = Home::with_every_launcher();
    let fixture = Fixture::new();
    let root = fixture.library.admit().unwrap();
    let names = |path: &str| {
        let found = chosen(&Outside::open(&root, &home.path(path)).unwrap());
        found.iter().map(describe).collect::<Vec<_>>()
    };
    for (path, expected) in [
        ("data/PrismLauncher", 3),
        ("data/PrismLauncher/instances", 3),
        ("data/PrismLauncher/instances/Skyblock", 1),
        ("data/PrismLauncher/instances/Skyblock/minecraft", 1),
        ("data/ModrinthApp", 2),
        ("data/ModrinthApp/profiles/Cozy", 1),
        ("Documents/curseforge", 1),
        ("Documents/curseforge/minecraft/Instances", 1),
        ("Documents/curseforge/minecraft/Instances/Create", 1),
        (".technic/modpacks/tekkit", 1),
        (".minecraft", 4),
        (".minecraft/versions/Dragons", 1),
        (".sklauncher/instances", 2),
        ("Documents", 0),
    ] {
        assert_eq!(names(path).len(), expected, "{path}: {:?}", names(path));
    }
    let clean = ["Pcl | Clean | 1.21.4"];
    for path in [
        "games/pcl",
        "games/pcl/.minecraft",
        "games/pcl/.minecraft/versions/Clean",
    ] {
        assert_eq!(names(path), clean, "{path}");
    }
    let [clean] = &chosen(&Outside::open(&root, &home.path("games/pcl")).unwrap())[..] else {
        panic!("one instance")
    };
    assert_eq!(clean.settings.max_memory_mb, 5632);
    assert_eq!(clean.notes, [Note::OptiFine]);
    assert_eq!(names("elsewhere"), ["Folder | elsewhere | Unknown"]);
    // Axial's own folder is never a source.
    assert!(Outside::open(&root, fixture.root.path()).is_err());
}

#[test]
fn a_game_folder_never_loses_its_loader() {
    let home = Home::new();
    let fabric = "[main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.5\n";
    let cut = "[main/INFO] [cpw.mods.modlauncher.Launcher/MODLAUNCHER]: ModLauncher run";
    let plain = "[Render thread/INFO]: Setting user: Someone\n";
    for (name, log, is_modded, expected) in [
        ("Fabric", Some(fabric), true, "1.21.1 fabric 0.16.5"),
        ("Cut off", Some(cut), true, "Unknown"),
        ("No log", None, true, "Unknown"),
        ("Vanilla", Some(plain), false, "1.21.4"),
        ("Old vanilla", None, false, "1.21.4"),
    ] {
        home.world(&format!("{name}/saves/World"), "1.21.4", is_modded);
        if let Some(log) = log {
            home.write(&format!("{name}/logs/latest.log"), log);
        }
        let fixture = Fixture::new();
        let root = fixture.library.admit().unwrap();
        let found = chosen(&Outside::open(&root, &home.path(name)).unwrap());
        let expected = format!("Folder | {name} | {expected}");
        assert_eq!(found.iter().map(describe).collect::<Vec<_>>(), [expected]);
    }
    // It was only started once and has neither a world nor a mod.
    home.write("New/logs/latest.log", fabric);
    home.write("New/options.txt", "");
    let fixture = Fixture::new();
    let root = fixture.library.admit().unwrap();
    let found = chosen(&Outside::open(&root, &home.path("New")).unwrap());
    assert_eq!(describe(&found[0]), "Folder | New | 1.21.1 fabric 0.16.5");
}

fn service(
    home: &Home,
    setup: &std::sync::Arc<crate::instances::setup::SetupService>,
    instances: &std::sync::Arc<InstanceService>,
    content: ContentService,
) -> ImportService {
    let guard = Guard::new(instances.registry().shared_storage(), content.clone());
    ImportService::with_places(
        instances.clone(),
        setup.clone(),
        content.into(),
        guard,
        home.places(),
    )
}

async fn settled(service: &ImportService) -> ImportState {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let state = service.snapshot();
            if let Some(state) = state.filter(|state| !state.looking && !state.copying) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the import settles")
}

fn request(ids: &[u32]) -> StartImportRequest {
    StartImportRequest {
        ids: ids.to_vec(),
        java_arguments: false,
    }
}

fn named<'a>(state: &'a ImportState, name: &str) -> &'a ImportInstance {
    state
        .instances
        .iter()
        .find(|instance| instance.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"))
}

/// Only what belongs to 1.21.4, the one version this fixture has installed.
fn plain_home() -> Home {
    let home = Home::new();
    home.prism();
    home.json(
        "data/atlauncher/instances/Other/instance.json",
        json!({ "id": "1.21.4", "launcher": { "name": "Other" } }),
    );
    home.write("data/atlauncher/instances/Other/saves/World/level.dat", "x");
    // This launcher moves the mods that are switched off.
    home.write(
        "data/atlauncher/instances/Other/disabledmods/off.jar",
        "off",
    );
    home
}

#[tokio::test]
async fn an_instance_comes_along_complete_and_its_mods_are_recognised() {
    let home = plain_home();
    let game = home.path("data/PrismLauncher/instances/Skyblock/minecraft");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/hosts", game.join("config/link.txt")).unwrap();
        std::os::unix::fs::symlink(home.path("elsewhere"), game.join("resourcepacks")).unwrap();
        // The Modrinth App keeps one server list for all instances.
        std::fs::rename(game.join("servers.dat"), home.path("all servers.dat")).unwrap();
        std::os::unix::fs::symlink(home.path("all servers.dat"), game.join("servers.dat")).unwrap();
    }
    // Prism can copy an instance with hard links, so two instances share these files.
    std::fs::hard_link(game.join("mods/known.jar"), home.path("shared mod")).unwrap();
    std::fs::hard_link(game.join("../mmc-pack.json"), home.path("shared pack")).unwrap();
    let before = home.contents();
    let (_root, setup, instances) = ready_fixture().await;
    create(&instances, "Skyblock").await;
    let hash = {
        use sha2::Digest;
        hex::encode(sha2::Sha512::digest(b"known"))
    };
    let (content, provider) = metadata_provider(vec![
        json!({ &hash: {
            "project_id": "known", "id": "known-v1", "name": "Known", "version_number": "1",
            "version_type": "release", "loaders": ["fabric"], "game_versions": ["1.21.4"],
            "files": [{ "filename": "known.jar", "url": "https://cdn.example.com/known.jar", "size": 5,
                "primary": true, "hashes": { "sha512": &hash } }],
            "dependencies": [],
        }})
        .to_string(),
        "[]".into(),
    ])
    .await;
    let service = service(&home, &setup, &instances, content);
    service.look(None).unwrap();
    let state = settled(&service).await;
    let skyblock = named(&state, "Skyblock");
    assert_eq!((skyblock.mods, skyblock.worlds), (3, 1));
    assert_eq!(skyblock.problem, None);
    assert!(skyblock.java_arguments && !named(&state, "Other").java_arguments);
    let bytes = skyblock.bytes.unwrap();
    assert!((9000..11_000).contains(&bytes), "{bytes}");
    assert!(named(&state, "Lite").problem.is_some());

    let id = skyblock.id;
    assert_eq!(
        service
            .start(request(&[named(&state, "Lite").id]))
            .unwrap_err(),
        ImportError::Changed
    );
    service
        .start(StartImportRequest {
            ids: vec![id],
            java_arguments: true,
        })
        .unwrap();
    let state = settled(&service).await;
    provider.await.unwrap();
    let skyblock = named(&state, "Skyblock");
    let ImportProgress::Done { instance_id } = &skyblock.progress else {
        panic!("{skyblock:?}")
    };
    let instance = instances.directories.admit(instance_id).unwrap();
    let record = &instance.record().instance;
    assert_eq!(record.name, "Skyblock 2");
    assert_eq!(record.version_id, "1.21.4");
    assert_eq!(record.last_played_at, "2025-11-24T16:00:00+00:00");
    assert_eq!(record.settings.max_memory_mb, 4096);
    assert_eq!(record.settings.extra_jvm_args, "-Xss2m");

    let copy = payload_path(&instances, instance_id);
    for path in [
        "saves/Island/level.dat",
        "saves/Island/region/r.0.0.mca",
        "mods/known.jar",
        "mods/own.jar.disabled",
        "mods/both.jar",
        "config/deep/er/mod.toml",
        "options.txt",
        "servers.dat",
        "screenshots/one.png",
        "kubejs/start.js",
    ] {
        assert_eq!(
            std::fs::read(copy.join(path)).unwrap(),
            std::fs::read(game.join(path)).unwrap(),
            "{path}"
        );
        let date = |folder: &Path| folder.join(path).metadata().unwrap().modified().unwrap();
        assert_eq!(date(&copy), date(&game), "{path}");
    }
    for path in [
        "saves/Island/session.lock",
        "mods/both.jar.disabled",
        "config/ias.json",
        "config/link.txt",
        "logs/latest.log",
    ] {
        assert!(!copy.join(path).exists(), "{path}");
    }
    let manifest =
        ContentManifest::decode_managed(Some(&std::fs::read(copy.join(MANIFEST_FILE)).unwrap()))
            .unwrap();
    assert_eq!(manifest.entries().len(), 1);
    assert_eq!(manifest.entries()[0].project_id(), "known");
    let notes = skyblock.notes.join("\n");
    assert!(notes.contains("2 mods aren't on Modrinth"), "{notes}");
    assert!(notes.contains("A switched-off mod"), "{notes}");
    assert!(notes.contains("Java arguments that Axial sets"), "{notes}");
    assert!(
        notes.contains("1 file with sign-ins stayed behind: config/ias.json"),
        "{notes}"
    );
    #[cfg(unix)]
    assert!(notes.contains("config/link.txt, resourcepacks"), "{notes}");
    std::fs::write(copy.join("mods/known.jar"), "played").unwrap();
    assert_eq!(home.contents(), before);
}

#[tokio::test]
async fn one_bad_instance_does_not_stop_the_others_and_leaves_nothing() {
    let home = plain_home();
    let (_root, setup, instances) = ready_fixture().await;
    let (content, _provider) = metadata_provider(vec!["[".into(), "[".into()]).await;
    let service = service(&home, &setup, &instances, content);
    service.look(None).unwrap();
    let state = settled(&service).await;
    let both = request(&["Other", "Skyblock"].map(|name| named(&state, name).id));
    let folder = home.path("data/atlauncher/instances/Other");
    let away = home.path("away");
    std::fs::rename(&folder, &away).unwrap();
    service.start(both).unwrap();
    assert_eq!(service.look(None).unwrap_err(), ImportError::Busy);
    let state = settled(&service).await;
    let other = named(&state, "Other");
    assert_eq!(other.progress, ImportProgress::Failed);
    assert_eq!(
        other.problem.as_deref(),
        Some("Its game folder is missing.")
    );
    let skyblock = named(&state, "Skyblock");
    let ImportProgress::Done { instance_id } = &skyblock.progress else {
        panic!("{skyblock:?}")
    };
    // Nobody asked for the other launcher's Java arguments.
    let copy = instances.directories.admit(instance_id).unwrap();
    assert_eq!(copy.record().instance.settings.extra_jvm_args, "");
    assert!(
        skyblock
            .notes
            .iter()
            .any(|note| note.contains("couldn't reach Modrinth"))
    );
    assert_eq!(instances.registry().list().unwrap().len(), 1);

    std::fs::rename(&away, &folder).unwrap();
    service.start(request(&[other.id])).unwrap();
    let state = settled(&service).await;
    let other = named(&state, "Other");
    let ImportProgress::Done { instance_id } = &other.progress else {
        panic!("{other:?}")
    };
    assert_eq!((other.problem.as_ref(), other.mods), (None, 1));
    let copy = payload_path(&instances, instance_id);
    assert_eq!(
        std::fs::read(copy.join("mods/off.jar.disabled")).unwrap(),
        b"off"
    );
    for left in ["disabledmods", "instance.json"] {
        assert!(!copy.join(left).exists(), "{left}");
    }
    assert_eq!(instances.registry().list().unwrap().len(), 2);
}

#[tokio::test]
async fn stopping_removes_the_unfinished_copy_and_keeps_waiting_ones_out() {
    let home = plain_home();
    // Large enough that the copy is still running when it is stopped.
    for index in 0..400 {
        home.write(
            &format!("data/atlauncher/instances/Other/saves/World/region/r.{index}.mca"),
            vec![1; 200_000],
        );
    }
    let (_root, setup, instances) = ready_fixture().await;
    let (content, _provider) = metadata_provider(Vec::new()).await;
    let service = service(&home, &setup, &instances, content);
    service.look(None).unwrap();
    let state = settled(&service).await;
    let both = request(&["Other", "Skyblock"].map(|name| named(&state, name).id));
    service.start(both).unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if let ImportProgress::Copying { copied, total } =
                named(&service.snapshot().unwrap(), "Other").progress
                && copied > 0
            {
                assert!(copied < total);
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("copying begins");
    service.stop();
    let state = settled(&service).await;
    assert_eq!(named(&state, "Other").progress, ImportProgress::Stopped);
    assert_eq!(named(&state, "Skyblock").progress, ImportProgress::Stopped);
    assert!(instances.registry().list().unwrap().is_empty());
    assert!(instances.registry().pending().unwrap().is_empty());
    let folder = payload_path(&instances, &crate::instances::model::InstanceId::new());
    assert_eq!(
        std::fs::read_dir(folder.parent().unwrap()).unwrap().count(),
        0
    );
}

#[tokio::test]
async fn a_download_from_curseforge_is_known_until_it_changes() {
    let home = Home::new();
    home.write(
        "data/PrismLauncher/prismlauncher.cfg",
        "InstanceDir=instances",
    );
    let prism = home.prism_instance("Prism", "name=Prism\n", &[("net.minecraft", "1.21.4")]);
    let app = "Documents/curseforge/minecraft/Instances/App";
    let published = {
        use sha1::Digest;
        hex::encode(sha1::Sha1::digest(bad(b"")))
    };
    let hashes = json!([{ "type": 2, "value": "0" }, { "type": 1, "value": &published }]);
    home.json(
        &format!("{app}/minecraftinstance.json"),
        json!({ "name": "App", "gameVersion": "1.21.4", "installedAddons": [{ "installedFile": {
            "downloadUrl": "https://edge.forgecdn.net/files/1/2/mod.jar", "hashes": hashes } }] }),
    );
    home.write(
        &format!("{prism}/mods/.index/mod.pw.toml"),
        format!(
            "[download]\nhash = '{published}'\nhash-format = 'sha1'\nmode = 'metadata:curseforge'\n\n[update.curseforge]\nfile-id = 1\n"
        ),
    );
    for game in [app, &prism] {
        home.write(&format!("{game}/mods/same.jar"), bad(b""));
        home.write(&format!("{game}/mods/changed.jar"), bad(b"changed"));
    }
    let (_root, setup, instances) = ready_fixture().await;
    // Nobody answers, like without a network.
    let content = ContentService::at("http://127.0.0.1:9/");
    let guard = Guard::new(instances.registry().shared_storage(), content.clone());
    let service = service(&home, &setup, &instances, content);
    service.look(None).unwrap();
    let state = settled(&service).await;
    let both = ["App", "Prism"].map(|name| named(&state, name).id);
    service.start(request(&both)).unwrap();
    let state = settled(&service).await;
    let mut threats = guard.threats();
    for name in ["App", "Prism"] {
        let ImportProgress::Done { instance_id } = &named(&state, name).progress else {
            panic!("{state:?}")
        };
        let instance = instances.directories.admit(instance_id).unwrap();
        let mods = ModSet::observe(instance.game_directory()).unwrap();
        assert!(!guard.admits(instance_id, &mods).await);
        let asked = threats.try_recv().unwrap().files;
        assert_eq!(asked.keys().collect::<Vec<_>>(), ["changed.jar"], "{name}");
    }
}
