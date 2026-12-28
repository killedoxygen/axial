use super::{
    prepare::{Dump, PATIENCE, is_over},
    records::{BUDGET, Image, REFUSED, Record},
    *,
};
use crate::{
    launch::{compiler::Output, start},
    library::LibraryLifecycle,
};
use axial_minecraft::{launch::PATH_SEPARATOR, managed_path::ManagedLibraryTestAuthority};
use std::{fs, path::Path};

pub(super) fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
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
        compiler: crate::launch::compiler::digest().into(),
        launch: [0; 32],
        classes: None,
        image: Image::Ready {
            inputs: String::new(),
            outputs: vec![output(name, size)],
        },
    }
}

fn store() -> Store {
    let storage = MetadataStore::in_memory().unwrap();
    storage.migrate(&[MIGRATION, delivery::MIGRATION]).unwrap();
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
fn a_failed_launch_keeps_its_record_until_another_one_is_linked() {
    let store = store();
    store.put(&[1; 32], 0, Some(&image("first", 1))).unwrap();
    store.refuse(&[1; 32]).unwrap();
    let (failures, record) = store.get(&[1; 32]).unwrap();
    assert!(failures == REFUSED && record.is_some());
    assert!(is_over(failures, record.as_ref()));
    // Without an image it still has its table.
    assert!(is_over(PATIENCE, None) && !is_over(PATIENCE, record.as_ref()));
    store.put(&[2; 32], 0, Some(&image("second", 1))).unwrap();
    let (failures, record) = store.get(&[1; 32]).unwrap();
    assert!(failures == REFUSED && record.is_none());
    store.put(&[3; 32], 0, Some(&image("third", 1))).unwrap();
    assert!(store.get(&[2; 32]).is_none());
    store.refuse(&[4; 32]).unwrap();
    assert_eq!(store.get(&[4; 32]).unwrap().0, REFUSED);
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

fn launch(folder: &Path, args: &[&str]) -> Launch {
    Launch {
        program: folder.join("bin/java"),
        java: 21,
        main: "Main".into(),
        args: strings(args),
        folders: Vec::new(),
        loaders: Vec::new(),
        shares_libraries: false,
        layout: Vec::new(),
        arguments: [0; 32],
        base: [0; 32],
        inputs: [0; 32],
    }
}

#[test]
fn an_image_is_made_with_the_module_options_of_its_launch() {
    let temp = temporary();
    let options = [
        "--add-exports",
        "java.base/jdk.internal.misc=ALL-UNNAMED",
        "--enable-native-access=ALL-UNNAMED",
        "--add-opens=java.base/java.lang=ALL-UNNAMED",
        "--add-modules=ALL-MODULE-PATH",
    ];
    let dump = |options: &[&str], after: &[&str]| {
        let args = [&["-Xmx4096M"], options, &["-cp", "a.jar", "Main"], after].concat();
        Dump::of(&launch(temp.path(), &args), None, temp.path()).unwrap()
    };
    let own = dump(&options, &[]);
    assert_eq!(own.options, options);
    assert_eq!(own.inputs, dump(&options, &["--add-reads", "a=b"]).inputs);
    assert_ne!(own.inputs, dump(&options[2..], &[]).inputs);
}

#[test]
fn an_image_leaves_out_modules_that_its_java_cannot_find() {
    let temp = temporary();
    let kept = |java: u32, folder: &str| {
        // Forge names its first modules on the class path as well.
        let loader = format!("/{folder}/loader.jar");
        let modules = [loader.clone(), format!("/{folder}/module.jar")];
        let args = [
            "-p",
            &modules.join(PATH_SEPARATOR),
            "--add-opens=java.base/java.lang=module",
            "-cp",
            &loader,
            "Main",
        ];
        let launch = Launch {
            java,
            ..launch(temp.path(), &args)
        };
        let dump = Dump::of(&launch, None, temp.path()).unwrap();
        assert_eq!(
            dump.archives.contains("module.jar"),
            !dump.options.is_empty()
        );
        assert!(dump.archives.starts_with(&loader));
        !dump.options.is_empty()
    };
    for (folder, by_java_17, by_java_21) in [
        ("a+b/forge-47.4.0", true, true),
        ("a b", false, true),
        ("a%b#c", false, true),
        ("Größe", false, !cfg!(windows)),
    ] {
        assert_eq!(kept(17, folder), by_java_17, "{folder}");
        assert_eq!(kept(21, folder), by_java_21, "{folder}");
        assert!(kept(25, folder), "{folder}");
    }
}

#[test]
fn an_image_of_java_17_takes_the_class_path_from_a_folder_with_a_space() {
    let temp = temporary();
    let has_origins = |java: u32, folder: &str| {
        let library = temp.path().join(folder);
        let launch = Launch {
            java,
            ..launch(temp.path(), &["-cp", "game.jar", "Main"])
        };
        let dump = Dump::of(&launch, None, &library).unwrap();
        let mut class_path = vec!["game.jar".to_owned()];
        if !dump.options.is_empty() {
            class_path.push(compiler::path(&library).unwrap());
        }
        assert_eq!(dump.class_path, class_path.join(PATH_SEPARATOR));
        let archives: Vec<_> = dump.archives.split(PATH_SEPARATOR).collect();
        assert_eq!(archives, ["game.jar", &start::path(&library).unwrap()]);
        !dump.options.is_empty()
    };
    assert!(has_origins(17, "Application Support"));
    assert_eq!(has_origins(17, "Größe"), !cfg!(windows));
    assert!(!has_origins(17, "plain"));
    assert!(!has_origins(21, "Application Support"));
}

#[test]
fn an_image_serves_only_the_archives_that_it_was_made_with() {
    let temp = temporary();
    let jar = temp.path().join("game.jar");
    fs::write(&jar, b"game").unwrap();
    let launch = launch(temp.path(), &["-cp", &java_path(&jar).unwrap(), "Main"]);
    let mut record = image("game", 1);
    record.image = Image::Ready {
        inputs: Dump::of(&launch, None, temp.path()).unwrap().inputs,
        outputs: vec![output("game", 1)],
    };
    assert!(record.image(&launch, temp.path()).is_some());

    // The VM also refuses an equal archive that was written at another time.
    let file = fs::File::options().write(true).open(&jar).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert!(record.image(&launch, temp.path()).is_none());
}

#[test]
fn anything_that_changed_leaves_the_command_as_it_was() {
    let temp = temporary();
    let op = ManagedLibraryTestAuthority::open(temp.path()).unwrap();
    let (sha, file) = op.publish_compiled(b"patched", "jar").unwrap();
    let jar = temp.path().join("compiled").join(hex::encode(sha) + ".jar");
    let ordinary = "-XX:MetaspaceSize=64M";
    let stock = strings(&[ordinary, "-Xmx4G", "-cp", "loader.jar", "Main"]);
    let home = temporary();
    let mods = home.path().join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join("mod.jar"), "mod").unwrap();
    let library = LibraryLifecycle::open(home.path()).unwrap();
    let pin = library.admit().unwrap();
    let game = ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap();
    let mut linked = Linked {
        store: store(),
        inputs: [0; 32],
        main: "Main".into(),
        folders: Vec::new(),
        arguments: arguments(&stock, "Main", &[]),
        loaders: vec![("loader.jar".into(), "patched.jar".into())],
        properties: vec!["-Daxial.table=t".into()],
        mods: Some(ModSet::observe(&game).unwrap()),
        files: Arc::new(vec![file]),
        largest: jar.clone(),
        _published: op.use_published([]).unwrap(),
    };
    let expected = |added, limits: &[&str]| {
        let rest = strings(&["-Xmx4G", "-cp", "patched.jar", "Main"]);
        [strings(&[added]), strings(limits), rest].concat()
    };
    assert_eq!(
        linked.apply(Cow::Borrowed(&stock)),
        (true, Cow::Owned(expected("-Daxial.table=t", &[ordinary])))
    );
    // Class data that comes from an image needs its own limit.
    let limit = "-XX:MetaspaceSize=256M";
    let table = std::mem::replace(&mut linked.properties, strings(&[limit]));
    assert_eq!(
        linked.apply(Cow::Borrowed(&stock)),
        (true, Cow::Owned(expected(limit, &[])))
    );
    linked.properties = table;
    let other = strings(&["-Dmixin.debug=1", "-cp", "loader.jar", "Main"]);
    assert_eq!(
        linked.apply(Cow::Borrowed(&other)),
        (false, Cow::Borrowed(&other[..]))
    );

    // An equal mod in the place of another one is another mod.
    fs::rename(mods.join("mod.jar"), home.path().join("old.jar")).unwrap();
    fs::write(mods.join("mod.jar"), "mod").unwrap();
    assert_eq!(
        linked.apply(Cow::Borrowed(&stock)),
        (false, Cow::Borrowed(&stock[..]))
    );
    linked.mods = None;
    assert!(linked.apply(Cow::Borrowed(&stock)).0);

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
