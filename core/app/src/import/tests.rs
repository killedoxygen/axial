use super::{
    outside::Outside,
    places::{System, UserFolders, chosen, known, search},
    *,
};
use crate::{
    content::{
        catalog::ContentService,
        install::tests::metadata_provider,
        provenance::{ContentManifest, MANIFEST_FILE},
    },
    instances::{
        create::InstanceService,
        create::tests::{create, payload_path},
        setup::readiness_tests::ready_fixture,
    },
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
        home.curseforge();
        home.official();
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

    fn world(&self, path: &str, version: &str) {
        let mut bytes = Vec::new();
        let mut gzip = flate2::write::GzEncoder::new(&mut bytes, flate2::Compression::fast());
        gzip.write_all(&world::tests::level(version)).unwrap();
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
        self.world(&format!("{game}/saves/Island"), "1.21.4");
        self.write(&format!("{game}/saves/notes.txt"), "not a world");
        self.write(&format!("{game}/mods/known.jar"), "known");
        self.write(&format!("{game}/mods/own.jar.disabled"), "own");
        self.write(&format!("{game}/mods/both.jar"), "on");
        self.write(&format!("{game}/mods/both.jar.disabled"), "off");
        self.write(&format!("{game}/config/deep/er/mod.toml"), "a = 1");
        self.write(&format!("{game}/options.txt"), "fov:90");
        self.write(&format!("{game}/servers.dat"), "servers");
        self.write(&format!("{game}/screenshots/one.png"), "picture");
        self.write(&format!("{game}/kubejs/start.js"), "script");
        self.write(&format!("{game}/logs/latest.log"), "Setting user: SECRET");
        self.write(&format!("{game}/config/ias.json"), "SECRET");
        self.write(&format!("{game}/{MANIFEST_FILE}"), "foreign");
        self.prism_instance(
            "Old",
            "name=Lite\n",
            &[
                ("net.minecraft", "1.12.2"),
                ("com.mumfrey.liteloader", "1.12.2-SNAPSHOT"),
            ],
        );
        self.write("data/PrismLauncher/instances/Old/minecraft/options.txt", "");
        self.write(
            "data/PrismLauncher/instances/Broken/instance.cfg",
            "name=Broken",
        );
        self.write(
            "data/PrismLauncher/instances/Broken/minecraft/options.txt",
            "",
        );
        self.write("data/PrismLauncher/instances/Broken/mmc-pack.json", "{");
        self.write("data/PrismLauncher/instances/instgroups.json", "{}");
    }

    fn modrinth(&self) {
        self.write("data/ModrinthApp/profiles/Cozy/options.txt", "fov:80");
        drop(modrinth::tests::database(
            &self.path("data/ModrinthApp/app.db"),
            false,
        ));
    }

    fn curseforge(&self) {
        let mut text = b"\xef\xbb\xbf".to_vec();
        text.extend(
            json!({
                "name": "Create Together", "gameVersion": "1.20.1",
                "baseModLoader": { "name": "forge-47.2.0", "minecraftVersion": "1.20.1" },
                "lastPlayed": "2026-11-01T10:00:00.123Z",
                "isMemoryOverride": true, "allocatedMemory": 8192, "javaArgsOverride": "",
            })
            .to_string()
            .as_bytes(),
        );
        self.write(
            "Documents/curseforge/minecraft/Instances/Create/minecraftinstance.json",
            text,
        );
        self.write(
            "Documents/curseforge/minecraft/Instances/Create/mods/create.jar",
            "create",
        );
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
        self.json(
            ".minecraft/versions/1.21.4/1.21.4.json",
            json!({ "id": "1.21.4", "libraries": [] }),
        );
        self.json(
            ".minecraft/versions/fabric-loader-0.16.5-1.21.1/fabric-loader-0.16.5-1.21.1.json",
            json!({ "inheritsFrom": "1.21.1", "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.5" }] }),
        );
        self.world(".minecraft/saves/Plain", "1.21.4");
        self.world(".minecraft/saves/Modded", "1.21.1");
        self.write(".minecraft/mods/sodium.jar", "sodium");
        self.write(".minecraft/options.txt", "fov:70");
        self.write(".minecraft/screenshots/two.png", "picture");
        self.write("elsewhere/options.txt", "fov:60");
    }

    fn places(&self) -> Vec<places::Place> {
        known(
            System::Linux,
            &UserFolders {
                home: self.0.path().into(),
                data: self.path("data"),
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
    let root = fixture.library.admit_application_root().unwrap();
    let (mut found, problems) = search(&root, &home.places(), &CancellationToken::new());
    found.sort_by_key(describe);
    assert_eq!(
        found.iter().map(describe).collect::<Vec<_>>(),
        [
            "CurseForge | Create Together | 1.20.1 forge 47.2.0",
            "Minecraft | Latest release | 1.21.4",
            "Minecraft | Own folder | 1.21.4",
            "Minecraft | fabric-loader-1.21.1 | 1.21.1 fabric 0.16.5",
            "Modrinth | Cozy Farm | 1.21.1 fabric 0.16.9",
            "Modrinth | Gone | NoGameFolder",
            "Prism | Broken | Damaged",
            "Prism | Lite | Loader(\"LiteLoader\")",
            "Prism | Skyblock | 1.21.4",
        ]
    );
    let [create, latest, own, fabric, .., skyblock] = &found[..] else {
        unreachable!()
    };
    assert_eq!(create.settings.max_memory_mb, 8192);
    assert_eq!(
        create.last_played.as_deref(),
        Some("2026-11-01T10:00:00.123+00:00")
    );
    // The shared folder is divided by who played a world.
    assert_eq!(
        latest.shared,
        Some(Shared {
            worlds: vec!["Plain".into()],
            rest: true
        })
    );
    assert_eq!(
        fabric.shared,
        Some(Shared {
            worlds: vec!["Modded".into()],
            rest: false
        })
    );
    assert_eq!(
        (own.shared.as_ref(), &own.path),
        (None, &home.path("elsewhere"))
    );
    assert_eq!(skyblock.settings.extra_jvm_args, "-Xss2m -javaagent:x.jar");
    assert_eq!(skyblock.settings.max_memory_mb, 4096);
    assert_eq!(
        skyblock.picture,
        Some(home.path("data/PrismLauncher/icons/island.png"))
    );
    assert_eq!(
        skyblock.last_played.as_deref(),
        Some("2025-11-24T16:00:00+00:00")
    );
    assert!(problems.is_empty());
    assert_eq!(home.contents(), before);
}

#[test]
fn the_player_may_point_at_a_launcher_its_instances_or_one_of_them() {
    let home = Home::with_every_launcher();
    let fixture = Fixture::new();
    let root = fixture.library.admit_application_root().unwrap();
    let count = |path: &str| chosen(&Outside::open(&root, &home.path(path)).unwrap()).len();
    for (path, expected) in [
        ("data/PrismLauncher", 3),
        ("data/PrismLauncher/instances", 3),
        ("data/PrismLauncher/instances/Skyblock", 1),
        ("data/PrismLauncher/instances/Skyblock/minecraft", 1),
        ("data/ModrinthApp", 2),
        ("data/ModrinthApp/profiles/Cozy", 1),
        ("Documents/curseforge/minecraft", 1),
        ("Documents/curseforge/minecraft/Instances", 1),
        ("Documents/curseforge/minecraft/Instances/Create", 1),
        (".minecraft", 3),
        ("elsewhere", 0),
        ("Documents", 0),
    ] {
        assert_eq!(count(path), expected, "{path}");
    }
    // Axial's own folder is never a source.
    assert!(Outside::open(&root, fixture.root.path()).is_err());
}

fn service(
    home: &Home,
    setup: &std::sync::Arc<crate::instances::setup::SetupService>,
    instances: &std::sync::Arc<InstanceService>,
    content: ContentService,
) -> ImportService {
    ImportService::with_places(
        instances.clone(),
        setup.clone(),
        content.into(),
        instances.directories.library().clone(),
        instances.tasks.clone(),
        home.places(),
    )
}

async fn settled(service: &ImportService) -> ImportState {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let state = service.snapshot();
            if !state.looking && !state.copying {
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
    home.write(
        "data/PrismLauncher/instances/Other/instance.cfg",
        "name=Other",
    );
    home.json(
        "data/PrismLauncher/instances/Other/mmc-pack.json",
        json!({ "components": [{ "uid": "net.minecraft", "version": "1.21.4" }] }),
    );
    home.write(
        "data/PrismLauncher/instances/Other/minecraft/saves/World/level.dat",
        "x",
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
    assert_eq!(
        (skyblock.mods, skyblock.mods_off, skyblock.worlds),
        (3, 1, 1)
    );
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
    let folder = home.path("data/PrismLauncher/instances/Other/minecraft");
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
    assert!(matches!(other.progress, ImportProgress::Done { .. }));
    assert_eq!(other.problem, None);
    assert_eq!(instances.registry().list().unwrap().len(), 2);
}

#[tokio::test]
async fn stopping_removes_the_unfinished_copy_and_keeps_waiting_ones_out() {
    let home = plain_home();
    // Large enough that the copy is still running when it is stopped.
    for index in 0..400 {
        home.write(
            &format!(
                "data/PrismLauncher/instances/Other/minecraft/saves/World/region/r.{index}.mca"
            ),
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
                named(&service.snapshot(), "Other").progress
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
