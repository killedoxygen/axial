use super::*;
use crate::launch::compiler::{digest, java_path, printed};
use axial_minecraft::{launch::DownloadEntry, managed_path::ManagedLibraryTestAuthority};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::PathBuf};

const JAR: &[u8] = b"PK\x03\x04immutable artifact";

struct Fixture {
    build: Build,
    /// The command of the original launch.
    stock: Vec<String>,
    _library: ManagedLibraryTestAuthority,
    _folder: tempfile::TempDir,
}

fn frame() -> Vec<u8> {
    let size = (JAR.len() as u32).to_be_bytes();
    [&size[..], &Sha256::digest(JAR)[..], JAR].concat()
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let file = |name: &str| {
            let path = root.join(name);
            fs::write(&path, name).unwrap();
            path
        };
        let (signed, library) = (file("signed.jar"), file("library.jar"));
        let classpath = [&library, &signed].map(|path| java_path(path).unwrap());
        let classpath = std::env::join_paths(classpath).unwrap();
        let storage = Arc::new(MetadataStore::in_memory().unwrap());
        storage.migrate(&[MIGRATION, USES]).unwrap();
        let admitted = ManagedLibraryTestAuthority::open(&root).unwrap();
        Self {
            build: Build {
                op: admitted.operation().clone(),
                root,
                backend: Backend::Vanilla,
                java: 21,
                published: DownloadEntry {
                    sha1: hex::encode(Sha1::digest("signed.jar")),
                    size: 10,
                    url: String::new(),
                },
                client: signed.clone(),
                signed,
                patches: Vec::new(),
                libraries: vec![library],
                loader_libraries: Vec::new(),
                mappings: None,
                mods: None,
                slot: Slot::new(&storage, [2; 32]),
            },
            stock: vec![
                "-cp".into(),
                classpath.into_string().unwrap(),
                "Main".into(),
            ],
            _library: admitted,
            _folder: folder,
        }
    }

    /// With the delivery that the compiler made.
    fn made() -> Self {
        let fixture = Self::new();
        fixture.make();
        fixture
    }

    fn make(&self) {
        let inputs = self.build.inspect().unwrap();
        self.build.keep(inputs, &frame()).unwrap();
    }

    fn offer(&self) -> Offer {
        Offer::of(self.build.clone()).unwrap()
    }

    fn ready(&self) -> Arc<Prepared> {
        self.offer().ready.unwrap()
    }

    fn admit(&self, prepared: &Prepared) -> Option<Selection> {
        prepared.admit(&self.build.op, &self.build.root, &self.stock)
    }

    fn selects(&self, selection: &Selection) -> bool {
        let execution = select(Some(selection), &self.stock);
        if execution.backend == "original" {
            assert_eq!(execution.args.as_ref(), self.stock);
        }
        execution.backend == "vanilla"
    }

    fn artifact(&self) -> PathBuf {
        let name = format!("{}.jar", hex::encode(Sha256::digest(JAR)));
        self.build.root.join("compiled").join(name)
    }

    fn compiled(&self) -> BTreeSet<String> {
        let names = fs::read_dir(self.build.root.join("compiled")).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect()
    }
}

#[test]
fn a_finished_delivery_replaces_only_what_it_covers() {
    let fixture = Fixture::new();
    let cold = fixture.offer();
    assert!(cold.ready.is_none() && cold.missing() == "preparing");
    fixture.make();
    let files = fixture.compiled();
    fixture.make();
    assert_eq!(fixture.compiled(), files);

    let stock = &fixture.stock;
    let original = Execution {
        backend: "original",
        args: Cow::Borrowed(stock),
    };
    assert_eq!(select(None, stock), original);
    let prepared = fixture.ready();
    let selection = fixture.admit(&prepared).unwrap();
    let Execution { backend, args } = select(Some(&selection), stock);
    assert_eq!(backend, "vanilla");
    let artifact = java_path(&fixture.artifact()).unwrap();
    assert!(args[1].ends_with(&artifact) && stock[1].ends_with("signed.jar"));

    let mut conflict = stock.clone();
    conflict.insert(0, "-Dfabric.addMods=custom.jar".into());
    let (op, root) = (&fixture.build.op, &fixture.build.root);
    assert!(prepared.admit(op, root, &conflict).is_none());
    assert_eq!(select(Some(&selection), &conflict).args.as_ref(), conflict);
}

#[test]
fn an_equal_file_in_the_place_of_an_input_is_another_input() {
    let fixture = Fixture::made();
    let properties = [
        "-Djna.boot.library.path=managed",
        "-Dorg.lwjgl.util.NoHashChecks=true",
    ];
    let prepared = fixture.ready();
    let selection = fixture
        .admit(&prepared)
        .unwrap()
        .with_properties(properties.map(String::from).to_vec());
    assert!(selection.vanilla());
    assert_eq!(
        select(Some(&selection), &fixture.stock).args[..2],
        properties
    );
    let library = &fixture.build.libraries[0];
    fs::rename(library, library.with_file_name("old.jar")).unwrap();
    fs::write(library, "library.jar").unwrap();
    assert!(!fixture.selects(&selection));
    assert!(fixture.admit(&prepared).is_none());
    assert_eq!(fixture.offer().missing(), "changed");
}

#[test]
fn a_changed_delivery_yields_to_the_original() {
    let replace = |path: &Path| {
        fs::rename(path, path.with_extension("old"))?;
        fs::write(path, JAR)
    };
    let changes: [&dyn Fn(&Path) -> io::Result<()>; 3] = [
        &|path| fs::remove_file(path),
        &|path| fs::write(path, vec![0; JAR.len()]),
        &replace,
    ];
    for change in changes {
        let fixture = Fixture::made();
        let prepared = fixture.ready();
        let selection = fixture.admit(&prepared).unwrap();
        let artifact = fixture.artifact();
        if change(&artifact).is_err() && cfg!(windows) {
            // An open file cannot change there.
            assert!(fixture.selects(&selection));
            drop(selection);
            fs::remove_file(&artifact).unwrap();
        } else {
            assert!(!fixture.selects(&selection));
        }
        assert!(fixture.admit(&prepared).is_none());
        assert_eq!(fixture.offer().missing(), "changed");
    }
}

#[test]
fn a_game_that_failed_gets_no_other_delivery() {
    let fixture = Fixture::made();
    let selection = fixture.admit(&fixture.ready()).unwrap();
    selection.refuse().unwrap();
    let offer = fixture.offer();
    assert!(offer.ready.is_none() && offer.build.is_none());
    assert_eq!(offer.missing(), "failed");
}

#[test]
fn only_the_published_client_is_compiled() {
    let mut fixture = Fixture::new();
    fixture.build.inspect().unwrap();
    fixture.build.published.sha1 = "0".repeat(40);
    assert!(fixture.build.inspect().is_err());
}

#[test]
fn only_a_whole_archive_of_unchanged_inputs_is_kept() {
    let fixture = Fixture::new();
    let whole = frame();
    assert_eq!(printed(&whole).unwrap(), JAR);
    let mut other = whole.clone();
    *other.last_mut().unwrap() ^= 1;
    for broken in [&[][..], &whole[..20], &whole[..whole.len() - 1], &other] {
        let inputs = fixture.build.inspect().unwrap();
        assert!(fixture.build.keep(inputs, broken).is_err());
    }
    let inputs = fixture.build.inspect().unwrap();
    let library = &fixture.build.libraries[0];
    fs::rename(library, library.with_file_name("old.jar")).unwrap();
    fs::write(library, "library.jar").unwrap();
    assert!(fixture.build.keep(inputs, &whole).is_err());
    assert_eq!(fixture.offer().missing(), "preparing");
}

#[test]
fn a_file_in_the_library_does_not_vouch_for_itself() {
    let fixture = Fixture::made();
    let receipt = fixture
        .compiled()
        .into_iter()
        .find(|name| name.ends_with(".json"));
    let receipt = fixture.build.root.join("compiled").join(receipt.unwrap());
    let text = fs::read_to_string(&receipt).unwrap();
    let size = format!("\"size\":{}", JAR.len());
    assert!(text.contains(&size));
    fs::write(&receipt, text.replace(&size, "\"size\":1")).unwrap();
    assert_eq!(fixture.offer().missing(), "changed");
}

#[test]
fn a_delivery_leaves_with_the_last_instance_that_used_it() {
    let fixture = Fixture::made();
    let storage = fixture.build.slot.storage();
    let sweep = || {
        forget_unclaimed(storage).unwrap();
        let needed = needed(storage, &fixture.build.op, digest()).unwrap();
        let op = &fixture.build.op;
        op.sweep_published(|name| needed.contains(name)).unwrap();
    };
    let all = fixture.compiled();
    assert_eq!(all.len(), 2);
    let checked = Slot::new(storage, [9; 32]);
    checked.put(Answer::Yes).unwrap();
    let users = [InstanceId::new(), InstanceId::new()];
    for user in &users {
        fixture.ready().claim(user).unwrap();
    }
    forget(storage, &users[0]).unwrap();
    sweep();
    assert_eq!(fixture.compiled(), all);

    // The second one changed its mods. Its delivery stays the same.
    let ready = fixture.ready();
    let selection = fixture.admit(&ready).unwrap();
    let mut other = fixture.build.clone();
    other.slot = Slot::new(storage, [3; 32]);
    other.keep(other.inspect().unwrap(), &frame()).unwrap();
    let offer = Offer::of(other).unwrap();
    offer.ready.unwrap().claim(&users[1]).unwrap();
    sweep();
    assert_eq!(fixture.compiled(), all);
    assert_eq!(fixture.build.slot.get().unwrap(), None);

    // A game still runs with the archive.
    forget(storage, &users[1]).unwrap();
    sweep();
    assert!(fixture.artifact().is_file());
    assert!(fixture.selects(&selection));
    drop(selection);
    sweep();
    assert_eq!(fixture.compiled(), BTreeSet::new());
    assert_eq!(checked.get().unwrap(), Some(Answer::Yes));

    // A launch that was found just before gets no missing file.
    assert!(fixture.admit(&ready).is_none());
}

#[test]
fn a_receipt_of_another_compiler_keeps_nothing() {
    let fixture = Fixture::made();
    let (storage, op) = (fixture.build.slot.storage(), &fixture.build.op);
    let current = needed(storage, op, digest()).unwrap();
    assert!(current.is_superset(&fixture.compiled()));
    let later = needed(storage, op, "later").unwrap();
    assert_eq!(later, BTreeSet::from(["later.jar".to_owned()]));
}

#[test]
fn replacing_a_mod_before_spawn_discards_the_whole_selection() {
    use crate::{
        files::ScopedDirectory,
        library::{LibraryLifecycle, LibraryOpenOutcome},
    };
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().canonicalize().unwrap();
    let LibraryOpenOutcome::Ready(library) = LibraryLifecycle::open(&game) else {
        panic!("test root unavailable")
    };
    let pin = library.admit().unwrap();
    let scope = ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap();
    let mods = game.join("mods");
    fs::create_dir(&mods).unwrap();
    let path = mods.join("content.jar");
    fs::write(&path, "original").unwrap();
    let mut fixture = Fixture::made();
    fixture.build.mods = Some(ModSet::observe(&scope).unwrap());
    let selection = fixture.admit(&fixture.ready()).unwrap();
    assert!(fixture.selects(&selection));
    fs::rename(&path, game.join("removed.jar")).unwrap();
    fs::write(&path, "original").unwrap();
    assert!(!fixture.selects(&selection));
}
