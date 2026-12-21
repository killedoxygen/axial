use super::*;
use axial_minecraft::managed_path::ManagedLibraryTestAuthority;
use sha1::Sha1;
use std::fs;

const JAR: &[u8] = b"PK\x03\x04immutable artifact";

fn fixture(root: &Path) -> (Build, VersionJson, Vec<String>, Value) {
    let file = |name: &str| {
        let path = root.join(name);
        fs::write(&path, name).unwrap();
        Input {
            path,
            sha256: sha(name.as_bytes()),
        }
    };
    let compiler = file("compiler.jar");
    let signed = file("signed.jar");
    let library = file("library.jar");
    let cp =
        std::env::join_paths([&library.path, &signed.path].map(|p| java_path_argument(p).unwrap()))
            .unwrap()
            .into_string()
            .unwrap();
    let base = serde_json::from_value(json!({
        "id":"1.21.1", "type":"release", "javaVersion":{"majorVersion":21},
        "downloads":{"client":{"size":10, "sha1":hex::encode(Sha1::digest(b"signed.jar"))}}
    }))
    .unwrap();
    let manifest = json!({
        "format":2, "compilerDigest":compiler.sha256, "namespace":"named", "javaTarget":21,
        "inputs":{"client": signed.sha256, "patches":[], "libraries":[library.sha256],"official":null,"mappings":null},
        "capabilities":[{"id":"state_construction","status":"resolved","requires":[],"ownedClasses":["test/State"]}],
        "emitted":{"test/State":{"owner":"state_construction","sha256":sha(b"state"),"length":5}}
    });
    let build = Build {
        backend: Backend::Vanilla,
        compiler,
        signed: signed.clone(),
        loader_libraries: vec![],
        request: Request {
            java: 21,
            namespace: "named".into(),
            client: signed,
            libraries: vec![library],
            patches: vec![],
            mappings: None,
            official: None,
        },
    };
    (build, base, vec!["-cp".into(), cp, "Main".into()], manifest)
}

fn record(build: &Build, manifest: &Value) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"backend": "vanilla","version":"1.21.1","signed":build.signed.sha256,
        "classpathLibraries":1,"artifact":sha(JAR),"manifest":manifest,"inputs":[],"revision":null}),
    )
    .unwrap()
}

fn with_delivery(test: impl FnOnce(&Path, &ManagedLibraryOperation, &Prepared, &[String])) {
    with_published_delivery(|root, op, prepared, stock, _, _| test(root, op, prepared, stock))
}

pub(super) fn with_published_delivery(
    test: impl FnOnce(&Path, &ManagedLibraryOperation, &Prepared, &[String], &Build, &VersionJson),
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (build, base, stock, manifest) = fixture(&root);
    let missing_java = root.join("no-java");
    let pin = {
        let op = ManagedLibraryTestAuthority::open(&root).unwrap();
        let (_, proofs) = build.verify_inputs(&op, &root, &base, &[]).unwrap();
        let publish = |revision: &FileRevisionObservation| {
            let mut receipt: Receipt = serde_json::from_slice(&record(&build, &manifest))?;
            receipt.inputs = proofs.clone();
            receipt.revision = witness(revision);
            Ok(serde_json::to_vec(&receipt)?)
        };
        let (pin, _, _) = op.publish_compiled(JAR, publish).unwrap();
        assert_eq!(pin, op.publish_compiled(JAR, publish).unwrap().0);
        Some(pin)
    };
    let op = ManagedLibraryTestAuthority::open(&root).unwrap();
    assert!(
        build
            .prepare(&op, &root, &missing_java, &base, None)
            .is_err()
    );
    let prepared = build
        .prepare(&op, &root, &missing_java, &base, pin)
        .unwrap();
    assert_eq!(prepared.receipt(), hex::encode(pin.unwrap()));
    test(&root, &op, &prepared, &stock, &build, &base);
}

#[test]
fn reopens_only_pinned_outputs_and_preserves_original_command() {
    with_delivery(|root, op, prepared, stock| {
        assert!(prepared.matches(true, "vanilla", "1.21.1", 21));
        assert!(!prepared.matches(false, "vanilla", "1.21.1", 21));
        assert!(!prepared.matches(true, "vanilla", "future", 21));
        assert!(!prepared.matches(true, "fabric", "1.21.1", 21));
        assert!(!prepared.matches(true, "vanilla", "1.21.1", 25));
        assert!(matches!(
            select(None, stock),
            Execution {
                backend: "original",
                program: None,
                args: Cow::Borrowed(_)
            }
        ));
        let selection = prepared.admit(op, root, stock).unwrap();
        let Execution { backend, args, .. } = select(Some(&selection), stock);
        assert_eq!(backend, "vanilla");
        assert!(args[1].ends_with(&java_path_argument(&prepared.artifact.path).unwrap()));
        assert!(stock[1].ends_with("signed.jar"));
        let mut conflict = stock.to_vec();
        conflict.insert(0, "-Dfabric.addMods=custom.jar".into());
        assert!(prepared.admit(op, root, &conflict).is_none());
        assert_eq!(select(Some(&selection), &conflict).args.as_ref(), conflict);
    });
}

#[test]
fn same_bytes_at_a_new_input_binding_discard_the_prepared_launch() {
    with_delivery(|root, op, prepared, stock| {
        let properties = [
            "-Djna.boot.library.path=managed",
            "-Dorg.lwjgl.util.NoHashChecks=true",
        ];
        let selection = prepared
            .admit(op, root, stock)
            .unwrap()
            .with_properties(properties.map(String::from).to_vec());
        assert!(selection.vanilla());
        assert_eq!(select(Some(&selection), stock).args[..2], properties);
        let library = root.join("library.jar");
        fs::rename(&library, root.join("old.jar")).unwrap();
        fs::write(&library, "library.jar").unwrap();
        assert_eq!(
            select(Some(&selection), stock),
            Execution {
                backend: "original",
                program: None,
                args: Cow::Borrowed(stock)
            }
        );
        assert!(prepared.admit(op, root, stock).is_none());
    });
}

#[test]
fn new_artifact_identity_voids_admission_even_with_identical_bytes() {
    with_delivery(|root, op, prepared, stock| {
        let selection = prepared.admit(op, root, stock).unwrap();
        let jar = &prepared.artifact.path;
        if fs::rename(jar, root.join("prior.jar")).is_err() {
            assert_eq!(select(Some(&selection), stock).backend, "vanilla");
            return;
        }
        fs::write(jar, JAR).unwrap();
        assert_eq!(select(Some(&selection), stock).backend, "original");
        assert!(prepared.admit(op, root, stock).is_none());
    });
}

#[test]
fn library_pins_must_match_on_both_publication_and_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (mut build, base, _, _) = fixture(&root);
    let op = ManagedLibraryTestAuthority::open(&root).unwrap();
    let (_, proofs) = build.verify_inputs(&op, &root, &base, &[]).unwrap();
    build.bind(&proofs).unwrap();
    build.request.libraries[0].sha256 = "0".repeat(64);
    assert!(build.verify_inputs(&op, &root, &base, &[]).is_err());
    assert!(build.bind(&proofs).is_err());
}

#[test]
fn warm_evidence_still_requires_matching_bytes_and_official_digest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (build, mut base, _, _) = fixture(&root);
    let op = ManagedLibraryTestAuthority::open(&root).unwrap();
    let (_, known) = build.verify_inputs(&op, &root, &base, &[]).unwrap();
    let signed = base.downloads.client.as_mut().unwrap();
    let sha1 = std::mem::replace(&mut signed.sha1, "0".repeat(40));
    assert!(build.verify_inputs(&op, &root, &base, &known).is_err());
    base.downloads.client.as_mut().unwrap().sha1 = sha1;
    let path = root.join("signed.jar");
    let stamp = fs::metadata(&path).unwrap().modified().unwrap();
    fs::rename(&path, root.join("prior.jar")).unwrap();
    fs::write(&path, b"signed.bad").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    assert!(build.verify_inputs(&op, &root, &base, &known).is_err());
}

#[test]
fn missing_or_changed_artifact_at_spawn_yields_to_the_original() {
    for remove in [false, true] {
        with_delivery(|root, op, prepared, stock| {
            let selection = prepared.admit(op, root, stock).unwrap();
            let path = &prepared.artifact.path;
            let changed = if remove {
                fs::remove_file(path)
            } else {
                fs::write(path, vec![0; JAR.len()])
            };
            if changed.is_err() && cfg!(windows) {
                assert!(selection.valid());
                drop(selection);
                fs::remove_file(path).unwrap();
            } else {
                changed.unwrap();
                assert_eq!(select(Some(&selection), stock).args.as_ref(), stock);
            }
            assert!(prepared.admit(op, root, stock).is_none());
        });
    }
}

#[test]
fn interruption_before_receipt_is_recoverable_without_trusting_an_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (build, base, _, manifest) = fixture(&root);
    let bytes = record(&build, &manifest);
    let path = root.join("compiled").join(format!("{}.json", sha(&bytes)));
    fs::create_dir_all(&path).unwrap();
    {
        let op = ManagedLibraryTestAuthority::open(&root).unwrap();
        assert!(op.publish_compiled(JAR, |_| Ok(bytes.clone())).is_err());
        assert_eq!(
            fs::read(path.with_file_name(format!("{}.jar", sha(JAR)))).unwrap(),
            JAR
        );
    }
    fs::remove_dir(&path).unwrap();
    let op = ManagedLibraryTestAuthority::open(&root).unwrap();
    let pin = Some(Sha256::digest(&bytes).into());
    assert!(
        build
            .prepare(&op, &root, &root.join("missing"), &base, pin)
            .is_err()
    );
    op.publish_compiled(JAR, |_| Ok(bytes.clone())).unwrap();
    assert!(
        build
            .prepare(&op, &root, &root.join("missing"), &base, pin)
            .is_err()
    );
    let (_, proofs) = build.verify_inputs(&op, &root, &base, &[]).unwrap();
    let (pin, _, _) = op
        .publish_compiled(JAR, |revision| {
            let mut receipt: Receipt = serde_json::from_slice(&bytes)?;
            receipt.inputs = proofs;
            receipt.revision = witness(revision);
            Ok(serde_json::to_vec(&receipt)?)
        })
        .unwrap();
    build
        .prepare(&op, &root, &root.join("missing"), &base, Some(pin))
        .unwrap();
}

#[test]
fn manifest_is_bound_to_the_compiler_and_every_input() {
    let dir = tempfile::tempdir().unwrap();
    let (build, _, _, manifest) = fixture(&dir.path().canonicalize().unwrap());
    build.verify_manifest(&manifest).unwrap();
    for field in [
        "/compilerDigest",
        "/javaTarget",
        "/namespace",
        "/inputs/client",
        "/inputs/patches",
        "/inputs/libraries",
        "/inputs/official",
        "/inputs/mappings",
        "/emitted/test~1State/owner",
    ] {
        let mut changed = manifest.clone();
        *changed.pointer_mut(field).unwrap() = json!("different");
        assert!(build.verify_manifest(&changed).is_err(), "{field}");
    }
}

#[test]
fn validates_each_active_owner_and_its_prerequisites() {
    let dir = tempfile::tempdir().unwrap();
    let (build, _, _, mut manifest) = fixture(&dir.path().canonicalize().unwrap());
    assert!(!emits(&manifest, "window_icon"));
    manifest["capabilities"].as_array_mut().unwrap().push(json!({
        "id":"window_icon","requires":["state_construction"],"status":"resolved","ownedClasses":["test/Other"]
    }));
    assert!(build.verify_manifest(&manifest).is_err());
    manifest["emitted"]["test/Other"] =
        json!({"owner":"window_icon","sha256":sha(b"class"),"length":5});
    manifest["emitted"]["axial/runtime/Input"] =
        json!({"owner":"runtime","sha256":sha(b"input"),"length":5});
    build.verify_manifest(&manifest).unwrap();
    assert!(emits(&manifest, "window_icon"));
    manifest["capabilities"][0]["status"] = json!("refused");
    manifest["emitted"]
        .as_object_mut()
        .unwrap()
        .remove("test/State");
    assert!(build.verify_manifest(&manifest).is_err());
    manifest["capabilities"][1]["requires"] = json!([]);
    build.verify_manifest(&manifest).unwrap();
    manifest["emitted"]["axial/runtime/Input"]["owner"] = json!("window_icon");
    assert!(build.verify_manifest(&manifest).is_err());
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
    with_delivery(|root, op, prepared, stock| {
        let mut selection = prepared.admit(op, root, stock).unwrap();
        selection.mods = Some(ModSet::observe(&scope).unwrap());
        assert_eq!(select(Some(&selection), stock).backend, "vanilla");
        fs::rename(&path, game.join("removed.jar")).unwrap();
        fs::write(&path, "original").unwrap();
        assert_eq!(
            select(Some(&selection), stock),
            Execution {
                backend: "original",
                program: None,
                args: Cow::Borrowed(stock)
            }
        );
    });
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_waits_for_the_compiler_and_its_pipes() {
    use crate::tasks::TaskOwner;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (build, _, _, _) = fixture(&root);
    let java = root.join("test-compiler");
    fs::write(
        &java,
        "#!/bin/sh\necho $$ > \"$0.pid\"\nexec /bin/sleep 120\n",
    )
    .unwrap();
    fs::set_permissions(&java, fs::Permissions::from_mode(0o700)).unwrap();
    let tasks = TaskOwner::new(1).unwrap();
    let job = tasks
        .try_spawn((), move |cancel| async move {
            tokio::task::spawn_blocking(move || build.run(&java, &|| cancel.is_cancelled()))
                .await
                .unwrap()
        })
        .unwrap();
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(pid) = fs::read_to_string(root.join("test-compiler.pid"))
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|p| *p > 1)
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    tasks.shutdown(Duration::from_secs(5)).await.unwrap();
    let result = job.join().await.unwrap();
    assert!(result.is_err());
    let pid = pid.unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}
