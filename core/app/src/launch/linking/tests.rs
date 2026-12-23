use super::*;
use crate::library::{LibraryLifecycle, LibraryOpenOutcome};
use axial_minecraft::managed_path::ManagedLibraryTestAuthority;

fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn join(paths: &[&str]) -> String {
    paths.join(SEPARATOR)
}

#[test]
fn a_patched_loader_stands_where_the_original_stood() {
    let cp = join(&["a.jar", "loader.jar", "b.jar"]);
    let mut args = strings(&["-Xmx4G", "-cp", &cp, "Main"]);
    replace(&mut args, "loader.jar", "patched.jar").unwrap();
    let expected = join(&["a.jar", "patched.jar", "b.jar"]);
    assert_eq!(args, strings(&["-Xmx4G", "-cp", &expected, "Main"]));
    assert_eq!(
        own_classes(&expected, "patched.jar"),
        join(&["a.jar", "patched.jar"])
    );
    assert_eq!(own_classes(&expected, "module.jar"), "a.jar");
    assert!(replace(&mut args, "loader.jar", "patched.jar").is_err());

    // The class path of a module launcher repeats its modules.
    let modules = join(&["loader.jar", "asm.jar"]);
    for flag in [
        vec!["-p".to_owned(), modules.clone()],
        vec![format!("--module-path={modules}")],
    ] {
        let mut args = strings(&["-cp", &cp]);
        args.extend(flag);
        args.push("Main".into());
        replace(&mut args, "loader.jar", "patched.jar").unwrap();
        assert_eq!(args[1], join(&["a.jar", "b.jar"]));
        assert!(args[args.len() - 2].ends_with(&join(&["patched.jar", "asm.jar"])));
    }
}

#[test]
fn one_archive_loads_the_classes_of_a_game() {
    let of = |paths: &[&str]| {
        let paths = paths
            .iter()
            .map(|path| format!("/library/{path}"))
            .collect();
        loader(paths, "/library")
    };
    let modules =
        "net/neoforged/fancymodloader/securejarhandler/9.0.18/securejarhandler-9.0.18.jar";
    let launcher = "net/neoforged/fancymodloader/loader/9.0.18/loader-9.0.18.jar";
    // This one still carries the class that an older generation loaded the game with.
    let (kind, path) = of(&[launcher, "org/ow2/asm/asm/9/asm-9.jar", modules])
        .unwrap()
        .unwrap();
    assert_eq!(kind, "net/neoforged/fancymodloader/securejarhandler");
    assert!(path.ends_with(modules));
    let old = "cpw/mods/modlauncher/8.1.3/modlauncher-8.1.3.jar";
    assert_eq!(of(&[old, old]).unwrap().unwrap().0, SHARED_LIBRARIES);
    assert!(of(&[old, "cpw/mods/modlauncher/9.1.3/modlauncher-9.1.3.jar"]).is_err());
    assert!(of(&["org/ow2/asm/asm/9/asm-9.jar"]).unwrap().is_none());
}

#[test]
fn only_arguments_that_can_change_a_class_identify_a_launch() {
    let of = |args: &[&str], folders: &[&str]| arguments(&strings(args), "Main", &strings(folders));
    let folders = ["/n/1", "/game"];
    let first = of(
        &[
            "-Xmx4G",
            "-Djna.tmpdir=/n/1",
            "-Dtarget=/game",
            "-cp",
            "a",
            "Main",
            "--width",
            "9",
        ],
        &folders,
    );
    assert_eq!(
        first,
        of(
            &[
                "-Xmx2G",
                "-Xss1M",
                "-Djna.tmpdir=/n/2",
                "-Dtarget=/copy",
                "-Dminecraft.api.env=custom",
                "-cp",
                "a",
                "Main"
            ],
            &["/n/2", "/copy"],
        )
    );
    assert_ne!(
        first,
        of(
            &["-Djna.tmpdir=/n/1", "-Dtarget=/other", "-cp", "a", "Main"],
            &folders
        )
    );
}

/// A game folder, its copy after a loader ran there, and what that loader looked at.
fn linked_settings(
    window: bool,
    loader: impl FnOnce(&Path),
    looks: &[&str],
    test: impl FnOnce(&Path, &ScopedDirectory, io::Result<Settings>),
) {
    let temp = temporary();
    let folder = temp.path().join("game");
    for (path, text) in [
        ("config/read.toml", "read"),
        ("config/rewritten.toml", "old"),
        ("runs/84500_1797957906627.info", "crash"),
        ("config/keys.json", "{\"a\": 1, \"b\": [2, 3]}"),
        (
            "config/plain.properties",
            "#Mon Dec 21 16:59:35 CET 2026\nkey=a\\\n#b",
        ),
        ("mods/one.jar", "mod"),
        ("options.txt", "options"),
        ("saves/world/level.dat", "world"),
        (".cache/remapped.jar", "cache"),
    ] {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let LibraryOpenOutcome::Ready(owner) = LibraryLifecycle::open(temp.path()) else {
        panic!("could not open fixture");
    };
    let root = owner.admit().unwrap().files().unwrap();
    let game = root
        .open_directory(&crate::files::PortableName::new_exact("game").unwrap())
        .unwrap();
    let target = super::folder(temp.path());
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let copy = settings::Copy::of(&game, target.clone(), window).unwrap();
    assert!(target.join("saves").is_dir() && !target.join("saves/world").exists());
    assert!(!target.join(".cache").exists());
    assert_eq!(fs::read(target.join("mods/one.jar")).unwrap(), b"mod");
    loader(&target);
    let report = temp.path().join("report");
    fs::write(&report, looks.join("\0") + "\0").unwrap();
    test(&folder, &game, copy.settle(&game, &report));
    drop((game, root));
    owner.close_admission();
    assert!(matches!(
        owner.revoke_application_root().unwrap(),
        axial_fs::RootRevokeOutcome::Revoked
    ));
}

#[test]
fn a_linked_launch_needs_the_paths_that_its_loader_saw() {
    let loader = |copy: &Path| {
        fs::write(copy.join("config/rewritten.toml"), "new").unwrap();
        fs::write(copy.join("config/created.toml"), "default").unwrap();
    };
    let looks = [
        "p",
        "rconfig/read.toml",
        "rconfig/rewritten.toml",
        "rconfig/created.toml",
        "r./config/../config/absent.toml",
        "rconfig/plain.properties",
        "rconfig/keys.json",
        "poptions.txt",
        "pconfig/created.toml",
        "nconfig/listed",
        "r.cache/remapped.jar",
        "nmods",
        "r/elsewhere/settings",
    ];
    linked_settings(false, loader, &looks, |folder, game, settings| {
        let settings = settings.unwrap();
        assert!(settings.hold(game));
        let set = |name: &str, text: &str| {
            fs::write(folder.join("config").join(name), text).unwrap();
        };
        // The first real launch leaves the same files behind as the copy did.
        set("created.toml", "default");
        set("rewritten.toml", "new");
        set(
            "plain.properties",
            "#Tue Dec 22 07:00:01 GMT+01:00 2026\nkey=a\\\n#b",
        );
        set("keys.json", "{\"b\":[2,3],\"a\":1}");
        set("unread.toml", "written by a mod in the running game");
        fs::write(folder.join("options.txt"), "another volume").unwrap();
        fs::remove_file(folder.join(".cache/remapped.jar")).unwrap();
        assert!(settings.hold(game));
        for (name, text, original) in [
            ("read.toml", "changed", Some("read")),
            ("created.toml", "changed", Some("default")),
            ("rewritten.toml", "changed", Some("new")),
            (
                "keys.json",
                "{\"b\":[3,2],\"a\":1}",
                Some("{\"a\":1,\"b\":[2,3]}"),
            ),
            ("plain.properties", "key=a\\\n#c", Some("key=a\\\n#b")),
            ("absent.toml", "", None),
            ("listed/new.toml", "", None),
        ] {
            fs::create_dir_all(folder.join("config").join(name).parent().unwrap()).unwrap();
            set(name, text);
            assert!(!settings.hold(game), "{name}");
            match original {
                Some(original) => set(name, original),
                None => fs::remove_file(folder.join("config").join(name)).unwrap(),
            }
            let _ = fs::remove_dir(folder.join("config/listed"));
            assert!(settings.hold(game), "{name}");
        }
        fs::remove_file(folder.join("options.txt")).unwrap();
        assert!(!settings.hold(game));
    });
}

#[test]
fn only_what_a_run_leaves_behind_can_change_in_a_listed_folder() {
    let looks = ["nruns", "rruns/loader.log"];
    linked_settings(
        false,
        |_| {},
        &looks,
        |folder, game, settings| {
            let settings = settings.unwrap();
            let run = |name: &str| folder.join("runs").join(name);
            fs::rename(run("84500_1797957906627.info"), run("901234_18.info")).unwrap();
            assert!(!settings.hold(game));
            fs::rename(run("901234_18.info"), run("901234_1897957906627.info")).unwrap();
            assert!(settings.hold(game));
            fs::write(run("renderer12.tmp"), "").unwrap();
            fs::write(run("loader.log"), "").unwrap();
            fs::write(run("scan.cache"), "").unwrap();
            assert!(settings.hold(game));
            fs::write(run("1_2.info"), "").unwrap();
            assert!(!settings.hold(game));
        },
    );
}

#[test]
fn a_loader_cannot_depend_on_what_the_copy_left_out() {
    let looks = ["psaves", "rsaves/world/level.dat"];
    linked_settings(
        false,
        |_| {},
        &looks[..1],
        |_, _, settings| {
            assert!(settings.is_ok());
        },
    );
    linked_settings(
        false,
        |_| {},
        &looks,
        |_, _, settings| {
            assert!(settings.is_err());
        },
    );
}

#[test]
fn only_the_early_window_of_a_copy_differs() {
    let written = "earlyWindowControl = true\nearlyWindowWidth = 854\n#threads\nmaxThreads = -1\nempty = {}\n";
    let loader = |copy: &Path| {
        let path = copy.join("config/fml.toml");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, "earlyWindowControl = false\n");
        fs::write(path, text + "#threads\nmaxThreads = -1\n").unwrap();
    };
    linked_settings(
        true,
        loader,
        &["rconfig/fml.toml"],
        |folder, game, settings| {
            let settings = settings.unwrap();
            let path = folder.join("config/fml.toml");
            assert!(settings.hold(game));
            fs::write(&path, written).unwrap();
            assert!(settings.hold(game));
            fs::write(&path, written.replace("-1", "4")).unwrap();
            assert!(!settings.hold(game));
        },
    );
}

fn output(name: &str, size: u64) -> Output {
    Output {
        sha256: name.into(),
        size,
        revision: String::new(),
    }
}

fn image(name: &str, size: u64) -> Record {
    Record {
        compiler: crate::launch::delivery::compiler_digest().into(),
        classes: None,
        image: Image::Ready {
            inputs: String::new(),
            output: output(name, size),
        },
    }
}

fn store() -> Store {
    let storage = MetadataStore::in_memory().unwrap();
    storage
        .migrate(&[MIGRATION, enrollment::MIGRATION, enrollment::USES])
        .unwrap();
    Store {
        db: Arc::new(storage),
        instance: String::new(),
    }
}

fn never() -> Stop {
    Arc::new(|| false)
}

#[test]
fn the_launches_played_last_keep_their_files() {
    let temp = temporary();
    let op = ManagedLibraryTestAuthority::open(temp.path()).unwrap();
    let compiled = temp.path().join("compiled");
    fs::create_dir(&compiled).unwrap();
    let names = [
        "old.jsa",
        "shared.jsa",
        "new.jsa",
        "stale.jsa",
        "orphan.tab",
        "orphan.jar",
        "orphan.json",
        "orphan.txt",
        "used.jar",
        "other.md",
    ];
    for name in names {
        fs::write(compiled.join(name), name).unwrap();
    }
    let mut store = store();
    for (key, name, size) in [
        (1, "old", BUDGET),
        (2, "shared", BUDGET - 1),
        (3, "shared", BUDGET - 1),
        (4, "new", 1),
    ] {
        store.instance = key.to_string();
        store.put(&[key; 32], 0, Some(&image(name, size))).unwrap();
    }
    let mut stale = image("stale", 1);
    stale.compiler = "earlier".into();
    store.instance = "stale".into();
    store.put(&[6; 32], 0, Some(&stale)).unwrap();
    store.put(&[5; 32], REFUSED, None).unwrap();
    let used = op.use_published(["used.jar".to_owned()]).unwrap();
    let stop: Stop = Arc::new(|| true);
    store.sweep(&op, &stop).unwrap();
    assert!(names.iter().all(|name| compiled.join(name).exists()));
    store.sweep(&op, &never()).unwrap();
    let left: Vec<_> = names
        .into_iter()
        .filter(|name| compiled.join(name).exists())
        .collect();
    assert_eq!(left, ["shared.jsa", "new.jsa", "used.jar", "other.md"]);
    drop(used);
    store.sweep(&op, &never()).unwrap();
    assert!(!compiled.join("used.jar").exists());
    assert!(store.get(&[1; 32]).is_none());
    assert!(store.get(&[2; 32]).unwrap().1.is_some());
    assert_eq!(store.get(&[5; 32]).unwrap().0, REFUSED);
}

#[test]
fn a_deleted_instance_leaves_nothing_that_it_alone_used() {
    let temp = temporary();
    let op = ManagedLibraryTestAuthority::open(temp.path()).unwrap();
    let compiled = temp.path().join("compiled");
    fs::create_dir(&compiled).unwrap();
    let mut store = store();
    let ids: Vec<InstanceId> = (0..2).map(|_| InstanceId::new()).collect();
    for (key, name) in [(1, "own"), (2, "other")] {
        fs::write(compiled.join(name).with_extension("jsa"), name).unwrap();
        store.instance = ids[usize::from(key) - 1].to_string();
        store.put(&[key; 32], 0, Some(&image(name, 1))).unwrap();
    }
    let mut known = instances(&store.db);
    known.sort_by_key(|id| *id == ids[1]);
    assert_eq!(known, ids);
    forget(&store.db, &ids[0]).unwrap();
    assert_eq!(instances(&store.db), ids[1..]);
    clean(&store.db, &op, &never()).unwrap();
    assert!(!compiled.join("own.jsa").exists() && compiled.join("other.jsa").exists());
}

#[test]
fn anything_that_changed_leaves_the_command_as_it_was() {
    let temp = temporary();
    let op = ManagedLibraryTestAuthority::open(temp.path()).unwrap();
    let (sha, file) = op.publish_compiler_input(b"patched").unwrap();
    let jar = temp.path().join("compiled").join(hex::encode(sha) + ".jar");
    let stock = strings(&["-Xmx4G", "-cp", "loader.jar", "Main"]);
    let linked = Linked {
        store: store(),
        inputs: [0; 32],
        main: "Main".into(),
        folders: Vec::new(),
        arguments: arguments(&stock, "Main", &[]),
        loader: Some(("loader.jar".into(), "patched.jar".into())),
        properties: vec!["-Daxial.table=t".into()],
        files: vec![file],
        _published: op.use_published([]).unwrap(),
    };
    let expected = strings(&["-Daxial.table=t", "-Xmx4G", "-cp", "patched.jar", "Main"]);
    assert_eq!(
        linked.apply(Cow::Borrowed(&stock)),
        (true, Cow::Owned(expected))
    );
    let other = strings(&["-Dmixin.debug=1", "-cp", "loader.jar", "Main"]);
    assert_eq!(
        linked.apply(Cow::Borrowed(&other)),
        (false, Cow::Borrowed(&other[..]))
    );

    // A platform that locks mapped files cannot replace one either.
    if fs::rename(&jar, temp.path().join("moved.jar")).is_ok() {
        fs::write(&jar, b"patched").unwrap();
        assert_eq!(
            linked.apply(Cow::Borrowed(&stock)),
            (false, Cow::Borrowed(&stock[..]))
        );
    }
    linked.refuse().unwrap();
    let (failures, record) = linked.store.get(&[0; 32]).unwrap();
    assert!(failures >= PATIENCE && record.is_none());
}
