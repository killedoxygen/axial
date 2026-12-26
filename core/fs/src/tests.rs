use super::*;
use sha2::{Digest, Sha256};

fn acquire_test_root(path: &Path) -> RootSession {
    match RootSession::acquire(path) {
        RootSessionAcquireOutcome::Acquired(session) => session,
        RootSessionAcquireOutcome::NoEffect(error) => {
            panic!("root acquisition had no effect: {error}")
        }
        RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
            let initial_error = format!("{:?}", obligation.error());
            match obligation.reconcile() {
                RootSessionAcquireOutcome::Acquired(session) => session,
                RootSessionAcquireOutcome::NoEffect(error) => {
                    panic!("root acquisition reconciliation had no effect: {error}")
                }
                RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
                    let error = format!("{:?}", obligation.error());
                    let obligation = obligation
                        .cleanup()
                        .expect_err("acquired recovery owner refuses test cleanup");
                    obligation
                        .acknowledge_preserved()
                        .expect("acknowledge failed test acquisition");
                    panic!(
                        "root acquisition remained indeterminate: initial {initial_error}; retry {error}"
                    )
                }
            }
        }
    }
}

#[test]
fn root_session_creates_a_missing_nested_root() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let root_path = temporary.path().join("missing").join("nested-root");

    let session = acquire_test_root(&root_path);

    assert!(root_path.is_dir());
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn cloned_root_capabilities_serialize_multipage_enumeration() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let expected = (0..384)
        .map(|index| format!("entry-{index:03}-{}", "x".repeat(180)))
        .collect::<std::collections::BTreeSet<_>>();
    for name in &expected {
        std::fs::write(temporary.path().join(name), b"").expect("directory entry");
    }
    let session = acquire_test_root(temporary.path());
    let first = session.root().expect("first root capability");
    let second = session.root().expect("second root capability");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));

    let enumerate = |root: Directory, barrier: std::sync::Arc<std::sync::Barrier>| {
        std::thread::spawn(move || {
            barrier.wait();
            let mut observed = None;
            for _ in 0..8 {
                let listing = root.entries(512).expect("complete directory listing");
                assert_eq!(listing.state(), DirectoryListingState::Complete);
                let names = listing
                    .entries()
                    .iter()
                    .filter_map(DirectoryEntry::utf8_name)
                    .map(str::to_owned)
                    .collect::<std::collections::BTreeSet<_>>();
                if let Some(previous) = &observed {
                    assert_eq!(previous, &names);
                } else {
                    observed = Some(names);
                }
            }
            observed.expect("enumerated names")
        })
    };
    let first = enumerate(first, std::sync::Arc::clone(&barrier));
    let second = enumerate(second, barrier);
    let first = first.join().expect("first enumeration worker");
    let second = second.join().expect("second enumeration worker");

    assert_eq!(first, second);
    assert!(expected.is_subset(&first));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn absolute_projection_tolerates_one_harmless_sibling_change() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let root_path = temporary.path().join("projection-root");
    std::fs::create_dir(&root_path).expect("projection root");
    let session = acquire_test_root(&root_path);
    let root = session.root().expect("root capability");
    let target_name = root_path
        .file_name()
        .expect("projection root name")
        .to_os_string();
    let sibling = temporary.path().join("harmless-sibling");
    let mutations = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let hook_mutations = std::rc::Rc::clone(&mutations);
    let hook = platform::install_exact_directory_binding_test_hook(Box::new(move |name| {
        if name == target_name && hook_mutations.get() == 0 {
            std::fs::create_dir(&sibling).expect("create harmless sibling");
            hook_mutations.set(1);
        }
    }));

    root.validate_absolute_projection(&root_path)
        .expect("one sibling change does not invalidate the target");

    assert_eq!(mutations.get(), 1);
    drop(hook);
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn absolute_projection_tolerates_sustained_sibling_churn() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let root_path = temporary.path().join("projection-root");
    std::fs::create_dir(&root_path).expect("projection root");
    let session = acquire_test_root(&root_path);
    let root = session.root().expect("root capability");
    let target_name = root_path
        .file_name()
        .expect("projection root name")
        .to_os_string();
    let sibling_parent = temporary.path().to_path_buf();
    let mutations = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let hook_mutations = std::rc::Rc::clone(&mutations);
    let hook = platform::install_exact_directory_binding_test_hook(Box::new(move |name| {
        if name != target_name {
            return;
        }
        for mutation in 0..64 {
            let sibling = sibling_parent.join(format!("unstable-sibling-{mutation}"));
            std::fs::create_dir(&sibling).expect("create unstable sibling");
            std::fs::remove_dir(&sibling).expect("remove unstable sibling");
            hook_mutations.set(hook_mutations.get() + 1);
        }
    }));

    root.validate_absolute_projection(&root_path)
        .expect("sustained sibling churn does not invalidate the target");

    assert_eq!(mutations.get(), 64);
    drop(hook);
    root.validate_absolute_projection(&root_path)
        .expect("unchanged target remains valid after churn");
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn absolute_projection_refuses_case_alias_introduced_during_proof() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let root_path = temporary.path().join("projection-root");
    let alias_path = temporary.path().join("Projection-Root");
    std::fs::create_dir(&root_path).expect("projection root");
    let session = acquire_test_root(&root_path);
    let root = session.root().expect("root capability");
    let target_name = root_path
        .file_name()
        .expect("projection root name")
        .to_os_string();
    let hook_root = root_path.clone();
    let hook_alias = alias_path.clone();
    let renamed = std::rc::Rc::new(std::cell::Cell::new(false));
    let hook_renamed = std::rc::Rc::clone(&renamed);
    let hook = platform::install_exact_directory_binding_test_hook(Box::new(move |name| {
        if name == target_name && !hook_renamed.replace(true) {
            std::fs::rename(&hook_root, &hook_alias).expect("introduce case alias");
        }
    }));

    let error = root
        .validate_absolute_projection(&root_path)
        .expect_err("case alias must invalidate exact projection");

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(renamed.get());
    drop(hook);
    std::fs::rename(&alias_path, &root_path).expect("restore exact root spelling");
    root.validate_absolute_projection(&root_path)
        .expect("restored exact target remains valid");
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn admitted_absolute_directory_supports_staged_file_effects() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let app_root = temporary.path().join("app");
    let library = temporary.path().join("library");
    std::fs::create_dir(&app_root).expect("create app root");
    std::fs::create_dir(&library).expect("create library root");
    let session = acquire_test_root(&app_root);
    let admitted = session
        .admit_absolute_directory(&library)
        .expect("admit library");

    let staged = test_sealed_stage(&admitted, b"managed payload");
    let name = LeafName::new("published.bin").expect("published leaf");
    let published = require_test_promotion(staged.promote_no_replace(&admitted, &admitted, &name));

    drop(published);
    assert_eq!(
        std::fs::read(library.join("published.bin")).expect("published payload"),
        b"managed payload"
    );
    drop(admitted);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn sealed_stage_promotes_across_directories() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("source")).expect("source directory");
    std::fs::create_dir(temporary.path().join("destination")).expect("destination directory");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let source = root
        .open_directory(&LeafName::new("source").expect("source leaf"))
        .expect("source capability");
    let destination = root
        .open_directory(&LeafName::new("destination").expect("destination leaf"))
        .expect("destination capability");

    let staged = test_sealed_stage(&source, b"managed payload");
    let name = LeafName::new("published.bin").expect("published leaf");
    let published = require_test_promotion(staged.promote_no_replace(&source, &destination, &name));

    assert_eq!(
        published.read_bounded(32).expect("published payload"),
        b"managed payload"
    );
    drop((root, source, destination, published));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn sealed_stage_collision_is_no_effect() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("published.bin"), b"existing payload")
        .expect("collision destination");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let staged = test_sealed_stage(&root, b"new payload");
    let name = LeafName::new("published.bin").expect("published leaf");

    let staged = match staged.promote_no_replace(&root, &root, &name) {
        FilePromotionOutcome::NoEffect { item: staged, .. } => staged,
        FilePromotionOutcome::Applied(_) => panic!("collision replaced its destination"),
        FilePromotionOutcome::AppliedUnverified(obligation) => {
            panic!("collision remained indeterminate: {}", obligation.error())
        }
    };

    assert_eq!(
        std::fs::read(temporary.path().join("published.bin")).expect("collision payload"),
        b"existing payload"
    );
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn sealed_stage_refuses_content_revision_drift() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let staged = test_sealed_stage(&root, b"sealed payload");
    staged
        .file
        .handle
        .set_len(1)
        .expect("mutate sealed stage length");
    let name = LeafName::new("published.bin").expect("published leaf");

    let staged = match staged.promote_no_replace(&root, &root, &name) {
        FilePromotionOutcome::NoEffect { item: staged, .. } => staged,
        FilePromotionOutcome::Applied(_) => panic!("changed sealed stage was published"),
        FilePromotionOutcome::AppliedUnverified(obligation) => panic!(
            "changed sealed stage became indeterminate: {}",
            obligation.error()
        ),
    };

    assert!(!temporary.path().join("published.bin").exists());
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn sealed_stage_refuses_live_park_original_reservation() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let original_path = temporary.path().join("reserved.bin");
    std::fs::write(&original_path, b"original payload").expect("original file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_file(&root, "reserved.bin", "reserved.park", b"original payload");
    assert!(!original_path.exists());
    let staged = test_sealed_stage(&root, b"replacement payload");
    let destination = LeafName::new("RESERVED.BIN").expect("portable alias");

    let staged = match staged.promote_no_replace(&root, &root, &destination) {
        FilePromotionOutcome::NoEffect {
            error,
            item: staged,
        } => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            staged
        }
        FilePromotionOutcome::Applied(_) => panic!("stage occupied a live park reservation"),
        FilePromotionOutcome::AppliedUnverified(obligation) => panic!(
            "reserved stage promotion became indeterminate: {}",
            obligation.error()
        ),
    };
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    let restored = match parked.restore() {
        FileRestoreOutcome::Applied(file) => file,
        FileRestoreOutcome::NoEffect { error, .. } => {
            panic!("park restoration had no effect: {error}")
        }
        FileRestoreOutcome::AppliedUnverified(obligation) => {
            panic!("park restoration was indeterminate: {}", obligation.error())
        }
    };
    assert_eq!(
        std::fs::read(&original_path).expect("restored payload"),
        b"original payload"
    );

    drop((restored, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn file_park_checkout_roundtrip_preserves_learned_revision() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("record.bin"), b"payload").expect("record file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_file(&root, "record.bin", "record.park", b"payload");

    parked
        .validate_current()
        .expect("first checkout retained learned revision");
    parked
        .validate_current()
        .expect("second checkout restored learned revision");
    let restored = match parked.restore() {
        FileRestoreOutcome::Applied(file) => file,
        FileRestoreOutcome::NoEffect { error, .. } => {
            panic!("park restoration had no effect: {error}")
        }
        FileRestoreOutcome::AppliedUnverified(obligation) => {
            panic!("park restoration was indeterminate: {}", obligation.error())
        }
    };

    drop((restored, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn hardlink_aliases_cannot_hold_independent_file_parks() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("first.bin"), b"payload").expect("first file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let first = park_test_file(&root, "first.bin", "first.park", b"payload");
    std::fs::hard_link(
        temporary.path().join("first.park"),
        temporary.path().join("second.bin"),
    )
    .expect("second hardlink");
    std::fs::remove_file(temporary.path().join("first.park"))
        .expect("leave the retained inode at one disjoint link");
    let second_file = root
        .open_file(&LeafName::new("second.bin").expect("second leaf"))
        .expect("second capability");
    let second_revision = second_file.revision().expect("second revision");
    let digest: [u8; 32] = Sha256::digest(b"payload").into();
    let request = second_file.park_request(ExpectedFileContent::new(second_revision, digest));

    let second_file = match root.park_file_as(
        request,
        LeafName::new("second.park").expect("second park leaf"),
        SyncMode::Full,
    ) {
        FileParkOutcome::NoEffect { error, request } => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            request.file
        }
        FileParkOutcome::Parked(_) => panic!("hardlink alias acquired a second park owner"),
        FileParkOutcome::Preserved { error, .. } => {
            panic!("hardlink conflict changed content: {error}")
        }
        FileParkOutcome::AppliedUnverified(obligation) => {
            panic!(
                "hardlink conflict became indeterminate: {}",
                obligation.error()
            )
        }
    };
    drop(second_file);
    std::fs::rename(
        temporary.path().join("second.bin"),
        temporary.path().join("first.park"),
    )
    .expect("restore first park topology");
    let restored = match first.restore() {
        FileRestoreOutcome::Applied(file) => file,
        FileRestoreOutcome::NoEffect { error, .. } => {
            panic!("first park restoration had no effect: {error}")
        }
        FileRestoreOutcome::AppliedUnverified(obligation) => {
            panic!(
                "first park restoration was indeterminate: {}",
                obligation.error()
            )
        }
    };

    drop((restored, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn unsettled_file_move_blocks_hardlink_alias_park_ownership() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("source.bin"), b"payload").expect("source file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let source = root
        .open_file(&LeafName::new("source.bin").expect("source leaf"))
        .expect("source capability");
    let authority = root.authority().expect("root authority");
    let operation = authority.enter().expect("move reservation operation");
    let mut movement = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: source.name.clone(),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("destination.bin").expect("destination leaf"),
        },
        None,
        Some(source.identity),
    )
    .expect("file move reservation");
    let rebind = std::fs::hard_link(
        temporary.path().join("source.bin"),
        temporary.path().join("alias.bin"),
    )
    .and_then(|()| std::fs::remove_file(temporary.path().join("source.bin")));
    if let Err(error) = rebind {
        movement
            .settle(&operation)
            .expect("failed-rebind move settlement");
        panic!("hardlink single-link rebind failed: {error}");
    }
    let alias = match root.open_file(&LeafName::new("alias.bin").expect("alias leaf")) {
        Ok(alias) => alias,
        Err(error) => {
            movement
                .settle(&operation)
                .expect("failed-admission move settlement");
            panic!("single-link alias admission failed: {error}");
        }
    };
    let revision = match alias.revision() {
        Ok(revision) => revision,
        Err(error) => {
            drop(alias);
            movement
                .settle(&operation)
                .expect("failed-revision move settlement");
            panic!("single-link alias revision failed: {error}");
        }
    };
    let digest: [u8; 32] = Sha256::digest(b"payload").into();
    let request = alias.park_request(ExpectedFileContent::new(revision, digest));

    let outcome = root.park_file_as(
        request,
        LeafName::new("alias.park").expect("alias park leaf"),
        SyncMode::Full,
    );
    let error = match outcome {
        FileParkOutcome::NoEffect { error, request } => {
            drop(request.file);
            error
        }
        unexpected => {
            movement
                .settle(&operation)
                .expect("unexpected-outcome move settlement");
            drop(operation);
            panic!("move-owned inode acquired a second park outcome: {unexpected:?}");
        }
    };
    if let Err(rebind) = std::fs::rename(
        temporary.path().join("alias.bin"),
        temporary.path().join("source.bin"),
    ) {
        movement
            .settle(&operation)
            .expect("failed-restore move settlement");
        panic!("single-link source restoration failed: {rebind}");
    }
    movement
        .settle(&operation)
        .expect("move reservation settlement");
    drop(operation);
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);

    drop((source, authority, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn replacement_handoff_link_survives_indeterminate_cleanup_until_no_effect() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("target.bin"), b"old payload").expect("target file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_file(&root, "target.bin", "target.park", b"old payload");
    let mut staged = test_sealed_stage(&root, b"new payload");
    let source_name = staged.file.name.clone();
    let destination_name = LeafName::new("target.bin").expect("target leaf");
    let attempt_id = staged
        .token
        .allocate_publication_attempt()
        .expect("publication attempt identity");
    let attempt = platform::prepare_publication(
        attempt_id,
        &staged.file.handle,
        staged.revision.size,
        staged.revision.stamp,
        root.inner.handle(),
        source_name.as_os_str(),
        root.inner.handle(),
        destination_name.as_os_str(),
    )
    .expect("prepare replacement publication");
    staged
        .token
        .prepare_promotion(
            &root,
            &destination_name,
            attempt_id,
            attempt,
            Some(&parked.token),
        )
        .expect("link replacement handoff");

    assert_eq!(
        parked
            .validate_current()
            .expect_err("linked park checkout")
            .kind(),
        io::ErrorKind::WouldBlock,
    );
    staged
        .token
        .update(StageRegistryPhase::Unresolved)
        .expect("mark indeterminate publication");
    assert_eq!(
        parked
            .validate_current()
            .expect_err("indeterminate link checkout")
            .kind(),
        io::ErrorKind::WouldBlock,
    );

    let staged_path = temporary.path().join(source_name.as_os_str());
    let displaced_stage_path = temporary.path().join("displaced-stage.bin");
    std::fs::rename(&staged_path, &displaced_stage_path).expect("displace stage binding");
    staged
        .token
        .discard()
        .expect_err("indeterminate cleanup must fail closed");
    assert_eq!(
        parked
            .validate_current()
            .expect_err("failed cleanup link checkout")
            .kind(),
        io::ErrorKind::WouldBlock,
    );

    std::fs::rename(&displaced_stage_path, &staged_path).expect("restore stage binding");
    staged
        .token
        .update(StageRegistryPhase::Sealed)
        .expect("classify publication as no effect");
    parked
        .validate_current()
        .expect("no-effect classification released park link");
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    let restored = match parked.restore() {
        FileRestoreOutcome::Applied(file) => file,
        FileRestoreOutcome::NoEffect { error, .. } => {
            panic!("park restoration had no effect: {error}")
        }
        FileRestoreOutcome::AppliedUnverified(obligation) => {
            panic!("park restoration was indeterminate: {}", obligation.error())
        }
    };

    drop((restored, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn absolute_descendant_admission_cannot_bypass_directory_park_reservation() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("tree")).expect("test tree");
    std::fs::create_dir(temporary.path().join("tree/child")).expect("test child");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "tree", "tree.park");
    let admitted = session
        .admit_absolute_directory(&temporary.path().join("tree.park/child"))
        .expect("absolute parked descendant");
    let authority = admitted.authority().expect("descendant authority");
    let operation = authority.enter().expect("descendant operation");
    let stage_name = LeafName::new("nested-stage.bin").expect("nested stage leaf");
    let error = authority
        .reserve_stage_create(&operation, &admitted, &stage_name)
        .expect_err("absolute admission bypassed directory park reservation");
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    drop((operation, authority, admitted));

    let restored = match parked.restore() {
        DirectoryRestoreOutcome::Applied(directory) => directory,
        DirectoryRestoreOutcome::NoEffect { error, .. } => {
            panic!("directory restoration had no effect: {error}")
        }
        DirectoryRestoreOutcome::AppliedUnverified(obligation) => {
            panic!(
                "directory restoration was indeterminate: {}",
                obligation.error()
            )
        }
    };
    drop((restored, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn directory_subtree_reservations_reject_nested_owners_in_both_orders() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("tree")).expect("test tree");
    std::fs::create_dir(temporary.path().join("tree/child")).expect("test child");
    std::fs::write(temporary.path().join("tree/child/owned.bin"), b"payload").expect("nested file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let tree = root
        .open_directory(&LeafName::new("tree").expect("tree leaf"))
        .expect("tree capability");
    let child = tree
        .open_directory(&LeafName::new("child").expect("child leaf"))
        .expect("child capability");
    let nested_park = park_test_file(&child, "owned.bin", "owned.park", b"payload");

    let tree = match tree.park_as(LeafName::new("tree.park").expect("tree park leaf")) {
        DirectoryParkOutcome::NoEffect {
            error,
            item: directory,
        } => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            directory
        }
        DirectoryParkOutcome::Applied(_) => {
            panic!("directory park ignored a nested file park owner")
        }
        DirectoryParkOutcome::AppliedUnverified(obligation) => panic!(
            "directory park conflict became indeterminate: {}",
            obligation.error()
        ),
    };
    let nested_file = match nested_park.restore() {
        FileRestoreOutcome::Applied(file) => file,
        FileRestoreOutcome::NoEffect { error, .. } => {
            panic!("nested file restoration had no effect: {error}")
        }
        FileRestoreOutcome::AppliedUnverified(obligation) => {
            panic!(
                "nested file restoration was indeterminate: {}",
                obligation.error()
            )
        }
    };
    drop((nested_file, child));

    let parked_tree = match tree.park_as(LeafName::new("tree.park").expect("tree park leaf")) {
        DirectoryParkOutcome::Applied(parked) => parked,
        DirectoryParkOutcome::NoEffect { error, .. } => {
            panic!("tree park had no effect: {error}")
        }
        DirectoryParkOutcome::AppliedUnverified(obligation) => {
            panic!("tree park was indeterminate: {}", obligation.error())
        }
    };
    let parked_tree_view = root
        .open_directory(&LeafName::new("tree.park").expect("parked tree leaf"))
        .expect("parked tree capability");
    let parked_child = parked_tree_view
        .open_directory(&LeafName::new("child").expect("parked child leaf"))
        .expect("parked child capability");
    let authority = root.authority().expect("root authority");
    let operation = authority.enter().expect("nested reservation operation");
    assert_eq!(
        MoveEffectToken::reserve(
            &authority,
            &operation,
            NamespaceLeaf {
                parent: parked_child.clone(),
                name: LeafName::new("move-source").expect("move source"),
            },
            NamespaceLeaf {
                parent: parked_child.clone(),
                name: LeafName::new("move-destination").expect("move destination"),
            },
            None,
            None,
        )
        .expect_err("directory park must block a nested move")
        .kind(),
        io::ErrorKind::WouldBlock,
    );
    assert_eq!(
        authority
            .reserve_stage_create(
                &operation,
                &parked_child,
                &LeafName::new("nested-stage").expect("nested stage"),
            )
            .expect_err("directory park must block a nested stage create")
            .kind(),
        io::ErrorKind::AlreadyExists,
    );
    assert_eq!(
        authority
            .reserve_directory_create(
                &operation,
                &parked_child,
                &LeafName::new("nested-directory").expect("nested directory"),
            )
            .err()
            .expect("directory park must block a nested directory create")
            .kind(),
        io::ErrorKind::AlreadyExists,
    );
    drop(operation);
    let staged = test_sealed_stage(&root, b"nested publication");
    let staged = match staged.promote_no_replace(
        &root,
        &parked_child,
        &LeafName::new("nested-publication").expect("nested publication"),
    ) {
        FilePromotionOutcome::NoEffect {
            error,
            item: staged,
        } => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            staged
        }
        FilePromotionOutcome::Applied(_) => {
            panic!("directory park allowed a nested stage promotion")
        }
        FilePromotionOutcome::AppliedUnverified(obligation) => panic!(
            "nested stage promotion conflict became indeterminate: {}",
            obligation.error()
        ),
    };
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    let nested_file = parked_child
        .open_file(&LeafName::new("owned.bin").expect("nested file leaf"))
        .expect("nested file capability");
    let revision = nested_file.revision().expect("nested revision");
    let digest: [u8; 32] = Sha256::digest(b"payload").into();
    let request = nested_file.park_request(ExpectedFileContent::new(revision, digest));
    let nested_file = match parked_child.park_file_as(
        request,
        LeafName::new("owned.second-park").expect("second nested park"),
        SyncMode::Full,
    ) {
        FileParkOutcome::NoEffect { error, request } => {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            request.file
        }
        FileParkOutcome::Parked(_) => {
            panic!("directory park ignored a nested file park registration")
        }
        FileParkOutcome::Preserved { error, .. } => {
            panic!("directory park conflict changed nested content: {error}")
        }
        FileParkOutcome::AppliedUnverified(obligation) => panic!(
            "nested file park conflict became indeterminate: {}",
            obligation.error()
        ),
    };
    drop((nested_file, parked_child, parked_tree_view, authority));
    let restored_tree = match parked_tree.restore() {
        DirectoryRestoreOutcome::Applied(directory) => directory,
        DirectoryRestoreOutcome::NoEffect { error, .. } => {
            panic!("tree restoration had no effect: {error}")
        }
        DirectoryRestoreOutcome::AppliedUnverified(obligation) => {
            panic!("tree restoration was indeterminate: {}", obligation.error())
        }
    };

    drop((restored_tree, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

fn create_before_attachment(
    operation: &CapabilityOperation,
    parent: &Directory,
    name: &LeafName,
) -> (DirectoryCreateEffectToken, platform::DirectoryHandle) {
    let (token, _state) = operation
        .authority
        .reserve_directory_create(operation, parent, name)
        .unwrap();
    let Ok(handle) = platform::create_directory(parent.inner.handle(), name.as_os_str()) else {
        panic!("native directory creation failed")
    };
    (token, handle)
}

fn attach_created(
    authority: &CapabilityAuthority,
    token: &DirectoryCreateEffectToken,
    created: platform::DirectoryHandle,
) {
    authority
        .state()
        .unwrap()
        .directory_create(token)
        .attach(created);
}

#[test]
fn directory_open_refuses_live_create_before_identity_attachment() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let authority = root.authority().expect("root authority");
    let operation = authority.enter().expect("directory create operation");
    let name = LeafName::new("created").expect("created leaf");
    let (mut token, created) = create_before_attachment(&operation, &root, &name);

    let error = root
        .open_directory(&LeafName::new("CREATED").expect("portable alias"))
        .expect_err("live create reservation must block directory admission");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);

    attach_created(&authority, &token, created);
    let directory = finish_directory_create(&authority, &operation, &mut token)
        .expect("finish directory creation");
    drop((directory, operation, authority, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn directory_open_rechecks_create_reservation_after_native_open() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("created")).expect("initial directory");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let authority = root.authority().expect("root authority");
    let name = LeafName::new("created").expect("created leaf");
    let prechecked = Arc::new(std::sync::Barrier::new(2));
    let resume = Arc::new(std::sync::Barrier::new(2));
    *authority
        .directory_open_pause
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(DirectoryOpenReservationPause {
        parent: root.inner.identity,
        name: name.clone(),
        prechecked: Arc::clone(&prechecked),
        resume: Arc::clone(&resume),
    });
    let opening = {
        let root = root.clone();
        let name = name.clone();
        std::thread::spawn(move || root.open_directory(&name))
    };
    prechecked.wait();

    std::fs::remove_dir(temporary.path().join("created")).expect("remove initial directory");
    let operation = authority.enter().expect("directory create operation");
    let (mut token, created) = create_before_attachment(&operation, &root, &name);
    attach_created(&authority, &token, created);
    resume.wait();

    let error = opening
        .join()
        .expect("directory open thread")
        .expect_err("post-open reservation recheck must reject admission");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    *authority
        .directory_open_pause
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = None;
    let directory = finish_directory_create(&authority, &operation, &mut token)
        .expect("finish directory creation");
    drop((directory, operation, authority, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn concurrent_creations_in_separate_parents_do_not_reserve_each_other() {
    let temporary = crate::test_tempdir().unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let start = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let workers = ["runtime", "instances"].map(|parent| {
            let DirectoryCreateOutcome::Created(parent) =
                root.create_directory(&LeafName::new(parent).unwrap())
            else {
                panic!("create parent")
            };
            let start = &start;
            scope.spawn(move || {
                start.wait();
                (0..64).all(|n| {
                    matches!(
                        parent.create_directory(&LeafName::new(n.to_string()).unwrap()),
                        DirectoryCreateOutcome::Created(_)
                    )
                })
            })
        });
        workers.map(|worker| worker.join().unwrap())
    });
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(results, [true; 2]);
}

#[test]
fn identity_pending_directory_create_blocks_nested_reservations() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let authority = root.authority().expect("root authority");
    let name = LeafName::new("created").expect("created leaf");
    let operation = authority.enter().expect("directory create operation");
    let (mut token, created) = create_before_attachment(&operation, &root, &name);
    let admitted = session
        .admit_absolute_directory(&temporary.path().join("created"))
        .expect("admit identity-pending directory");
    let nested_operation = authority.enter().expect("nested reservation operation");
    let nested_name = LeafName::new("nested-stage").expect("nested stage leaf");
    assert_eq!(
        authority
            .reserve_stage_create(&nested_operation, &admitted, &nested_name)
            .expect_err("identity-pending create must block nested stage")
            .kind(),
        io::ErrorKind::AlreadyExists,
    );
    assert_eq!(
        MoveEffectToken::reserve(
            &authority,
            &nested_operation,
            NamespaceLeaf {
                parent: admitted.clone(),
                name: LeafName::new("move-source").expect("move source"),
            },
            NamespaceLeaf {
                parent: admitted.clone(),
                name: LeafName::new("move-destination").expect("move destination"),
            },
            None,
            None,
        )
        .expect_err("identity-pending create must block nested move")
        .kind(),
        io::ErrorKind::WouldBlock,
    );
    drop(nested_operation);

    attach_created(&authority, &token, created);
    let directory = finish_directory_create(&authority, &operation, &mut token)
        .expect("finish directory creation");
    drop(operation);
    let operation = authority.enter().expect("settled nested reservation");
    let mut stage = authority
        .reserve_stage_create(&operation, &directory, &nested_name)
        .expect("settled create permits nested stage");
    let guard = authority
        .take_stage_create(&operation, &stage)
        .expect("nested stage checkout");
    guard.disarm(&mut stage, &operation);

    drop((operation, directory, admitted, authority, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn unix_observed_publication_runs_real_parent_barriers() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("destination")).expect("destination directory");
    let source_path = temporary.path().join("observed-stage.bin");
    let destination_path = temporary
        .path()
        .join("destination")
        .join("observed-publication.bin");
    std::fs::write(&source_path, b"observed payload").expect("observed stage");
    let staged_file = File::open(&source_path).expect("retained observed stage");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let destination = root
        .open_directory(&LeafName::new("destination").expect("destination leaf"))
        .expect("destination capability");
    let attempt_id = 1;
    let (sealed_size, sealed_stamp) =
        platform::file_receipt_fields(&staged_file).expect("observed stage revision");
    let mut attempt = platform::prepare_publication(
        attempt_id,
        &staged_file,
        sealed_size,
        sealed_stamp,
        root.inner.handle(),
        OsStr::new("observed-stage.bin"),
        destination.inner.handle(),
        OsStr::new("observed-publication.bin"),
    )
    .expect("prepare observed publication");
    std::fs::rename(&source_path, &destination_path).expect("externally observed publication");
    platform::settle_publication(
        &mut attempt,
        attempt_id,
        &staged_file,
        root.inner.handle(),
        OsStr::new("observed-stage.bin"),
        destination.inner.handle(),
        OsStr::new("observed-publication.bin"),
        Flush::Full,
    )
    .expect("settle observed publication");
    assert!(!attempt.is_attempted());

    drop((staged_file, root, destination));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn unix_publication_destination_barrier_failure_is_permanently_poisoned() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let source_path = temporary.path().join("stage.bin");
    std::fs::write(&source_path, b"destination barrier payload").expect("stage payload");
    let staged_file = File::open(&source_path).expect("retained stage");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let attempt_id = 1;
    let (sealed_size, sealed_stamp) =
        platform::file_receipt_fields(&staged_file).expect("stage revision");
    let mut receipt = platform::prepare_publication(
        attempt_id,
        &staged_file,
        sealed_size,
        sealed_stamp,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        root.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("prepare publication");
    platform::rename_no_replace(
        &mut receipt,
        attempt_id,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        &staged_file,
        root.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("apply publication");

    {
        let _fault =
            platform::install_publication_directory_sync_test_outcomes([Err(io::ErrorKind::Other)]);
        assert!(
            platform::settle_publication(
                &mut receipt,
                attempt_id,
                &staged_file,
                root.inner.handle(),
                OsStr::new("stage.bin"),
                root.inner.handle(),
                OsStr::new("published.bin"),
                Flush::Full,
            )
            .is_err()
        );
    }
    {
        let _would_succeed = platform::install_publication_directory_sync_test_outcomes([Ok(())]);
        assert!(
            platform::settle_publication(
                &mut receipt,
                attempt_id,
                &staged_file,
                root.inner.handle(),
                OsStr::new("stage.bin"),
                root.inner.handle(),
                OsStr::new("published.bin"),
                Flush::Full,
            )
            .is_err(),
            "a consumed destination barrier failure must never be retried into durability",
        );
    }

    drop((staged_file, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn unix_publication_source_barrier_failure_is_permanently_poisoned() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("destination")).expect("destination directory");
    let source_path = temporary.path().join("stage.bin");
    std::fs::write(&source_path, b"source barrier payload").expect("stage payload");
    let staged_file = File::open(&source_path).expect("retained stage");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let destination = root
        .open_directory(&LeafName::new("destination").expect("destination leaf"))
        .expect("destination capability");
    let attempt_id = 1;
    let (sealed_size, sealed_stamp) =
        platform::file_receipt_fields(&staged_file).expect("stage revision");
    let mut receipt = platform::prepare_publication(
        attempt_id,
        &staged_file,
        sealed_size,
        sealed_stamp,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        destination.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("prepare publication");
    platform::rename_no_replace(
        &mut receipt,
        attempt_id,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        &staged_file,
        destination.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("apply publication");

    {
        let _fault = platform::install_publication_directory_sync_test_outcomes([
            Ok(()),
            Err(io::ErrorKind::Other),
        ]);
        assert!(
            platform::settle_publication(
                &mut receipt,
                attempt_id,
                &staged_file,
                root.inner.handle(),
                OsStr::new("stage.bin"),
                destination.inner.handle(),
                OsStr::new("published.bin"),
                Flush::Full,
            )
            .is_err()
        );
    }
    {
        let _would_succeed =
            platform::install_publication_directory_sync_test_outcomes([Ok(()), Ok(())]);
        assert!(
            platform::settle_publication(
                &mut receipt,
                attempt_id,
                &staged_file,
                root.inner.handle(),
                OsStr::new("stage.bin"),
                destination.inner.handle(),
                OsStr::new("published.bin"),
                Flush::Full,
            )
            .is_err(),
            "a consumed source barrier failure must never be retried into durability",
        );
    }

    drop((staged_file, destination, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn publication_receipt_rejects_reuse_for_another_mutation() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let source_path = temporary.path().join("stage.bin");
    let other_path = temporary.path().join("other-stage.bin");
    std::fs::write(&source_path, b"payload").expect("stage payload");
    std::fs::write(&other_path, b"other payload").expect("other payload");
    std::fs::create_dir(temporary.path().join("other")).expect("other parent");
    let staged_file = File::open(&source_path).expect("retained stage");
    let other_file = File::open(&other_path).expect("other retained file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let other_parent = root
        .open_directory(&LeafName::new("other").expect("other parent leaf"))
        .expect("other parent capability");
    let attempt_id = 1;
    let (sealed_size, sealed_stamp) =
        platform::file_receipt_fields(&staged_file).expect("stage revision");
    let mut attempt = platform::prepare_publication(
        attempt_id,
        &staged_file,
        sealed_size,
        sealed_stamp,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        root.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("prepare reported publication");
    platform::rename_no_replace(
        &mut attempt,
        attempt_id,
        root.inner.handle(),
        OsStr::new("stage.bin"),
        &staged_file,
        root.inner.handle(),
        OsStr::new("published.bin"),
    )
    .expect("reported publication");
    let mut receipt = attempt;
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &other_file,
            root.inner.handle(),
            OsStr::new("stage.bin"),
            root.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id + 1,
            &staged_file,
            root.inner.handle(),
            OsStr::new("stage.bin"),
            root.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &staged_file,
            other_parent.inner.handle(),
            OsStr::new("stage.bin"),
            root.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &staged_file,
            root.inner.handle(),
            OsStr::new("stage.bin"),
            other_parent.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &staged_file,
            root.inner.handle(),
            OsStr::new("other-stage.bin"),
            root.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &staged_file,
            root.inner.handle(),
            OsStr::new("stage.bin"),
            root.inner.handle(),
            OsStr::new("other.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(
        platform::settle_publication(
            &mut receipt,
            attempt_id,
            &staged_file,
            root.inner.handle(),
            OsStr::new("stage.bin"),
            root.inner.handle(),
            OsStr::new("published.bin"),
            Flush::Full,
        )
        .is_ok()
    );

    drop((staged_file, other_file, other_parent, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn windows_publication_requires_reported_write_through_receipt() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let staged = test_sealed_stage(&root, b"unreported payload");
    let attempt_id = staged
        .token
        .allocate_publication_attempt()
        .expect("publication attempt identity");
    let mut attempt = platform::prepare_publication(
        attempt_id,
        &staged.file.handle,
        staged.revision.size,
        staged.revision.stamp,
        root.inner.handle(),
        staged.file.name.as_os_str(),
        root.inner.handle(),
        OsStr::new("unreported.bin"),
    )
    .expect("prepare unreported publication");

    assert!(
        platform::settle_publication(
            &mut attempt,
            attempt_id,
            &staged.file.handle,
            root.inner.handle(),
            staged.file.name.as_os_str(),
            root.inner.handle(),
            OsStr::new("unreported.bin"),
            Flush::Full,
        )
        .is_err()
    );
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));

    let staged = test_sealed_stage(&root, b"reported payload");
    let published = require_test_promotion(staged.promote_no_replace(
        &root,
        &root,
        &LeafName::new("reported.bin").expect("reported leaf"),
    ));

    drop((published, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn windows_committed_publication_receipt_rejects_cross_mutation() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("other-parent")).expect("other parent");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let other_parent = root
        .open_directory(&LeafName::new("other-parent").expect("other parent leaf"))
        .expect("other parent capability");
    let staged = test_sealed_stage(&root, b"committed payload");
    let source_name = staged.file.name.clone();
    let destination_name = LeafName::new("committed.bin").expect("destination leaf");
    let attempt_id = staged
        .token
        .allocate_publication_attempt()
        .expect("publication attempt identity");
    let restore_attempt_id = staged
        .token
        .allocate_publication_attempt()
        .expect("restore attempt identity");
    let mut attempt = platform::prepare_publication(
        attempt_id,
        &staged.file.handle,
        staged.revision.size,
        staged.revision.stamp,
        root.inner.handle(),
        source_name.as_os_str(),
        root.inner.handle(),
        destination_name.as_os_str(),
    )
    .expect("prepare publication");
    staged
        .token
        .prepare_promotion(&root, &destination_name, attempt_id, attempt.clone(), None)
        .expect("track publication attempt");
    platform::rename_no_replace(
        &mut attempt,
        attempt_id,
        root.inner.handle(),
        source_name.as_os_str(),
        &staged.file.handle,
        root.inner.handle(),
        destination_name.as_os_str(),
    )
    .expect("report publication");
    staged.token.record_publication(attempt_id, attempt.clone());
    let mut committed = attempt;
    staged
        .token
        .validate_publication_attempt(attempt_id, &committed)
        .expect("validate live publication attempt");
    platform::settle_publication(
        &mut committed,
        attempt_id,
        &staged.file.handle,
        root.inner.handle(),
        source_name.as_os_str(),
        root.inner.handle(),
        destination_name.as_os_str(),
        Flush::Full,
    )
    .expect("commit publication");
    staged
        .token
        .record_publication(attempt_id, committed.clone());
    platform::settle_publication(
        &mut committed,
        attempt_id,
        &staged.file.handle,
        root.inner.handle(),
        source_name.as_os_str(),
        root.inner.handle(),
        destination_name.as_os_str(),
        Flush::Full,
    )
    .expect("revalidate committed publication");

    let other = test_sealed_stage(&root, b"other payload");
    let wrong_destination = LeafName::new("other-destination.bin").expect("wrong destination");
    let cases = [
        (
            "attempt",
            attempt_id + 1,
            &staged.file.handle,
            root.inner.handle(),
            source_name.as_os_str(),
            root.inner.handle(),
            destination_name.as_os_str(),
        ),
        (
            "staged file",
            attempt_id,
            &other.file.handle,
            root.inner.handle(),
            source_name.as_os_str(),
            root.inner.handle(),
            destination_name.as_os_str(),
        ),
        (
            "source parent",
            attempt_id,
            &staged.file.handle,
            other_parent.inner.handle(),
            source_name.as_os_str(),
            root.inner.handle(),
            destination_name.as_os_str(),
        ),
        (
            "destination parent",
            attempt_id,
            &staged.file.handle,
            root.inner.handle(),
            source_name.as_os_str(),
            other_parent.inner.handle(),
            destination_name.as_os_str(),
        ),
        (
            "source leaf",
            attempt_id,
            &staged.file.handle,
            root.inner.handle(),
            other.file.name.as_os_str(),
            root.inner.handle(),
            destination_name.as_os_str(),
        ),
        (
            "destination leaf",
            attempt_id,
            &staged.file.handle,
            root.inner.handle(),
            source_name.as_os_str(),
            root.inner.handle(),
            wrong_destination.as_os_str(),
        ),
    ];
    for (
        label,
        candidate_attempt,
        candidate_file,
        candidate_source_parent,
        candidate_source_name,
        candidate_destination_parent,
        candidate_destination_name,
    ) in cases
    {
        assert!(
            platform::settle_publication(
                &mut committed,
                candidate_attempt,
                candidate_file,
                candidate_source_parent,
                candidate_source_name,
                candidate_destination_parent,
                candidate_destination_name,
                Flush::Full,
            )
            .is_err(),
            "committed receipt accepted a different {label}",
        );
    }

    assert!(matches!(other.discard(), StageDiscardOutcome::Discarded));
    let (restore_size, restore_stamp) =
        platform::file_receipt_fields(&staged.file.handle).expect("restore revision");
    let mut restore = platform::prepare_publication(
        restore_attempt_id,
        &staged.file.handle,
        restore_size,
        restore_stamp,
        root.inner.handle(),
        destination_name.as_os_str(),
        root.inner.handle(),
        source_name.as_os_str(),
    )
    .expect("prepare stage-binding restoration");
    platform::rename_no_replace(
        &mut restore,
        restore_attempt_id,
        root.inner.handle(),
        destination_name.as_os_str(),
        &staged.file.handle,
        root.inner.handle(),
        source_name.as_os_str(),
    )
    .expect("restore stage binding through retained handle");
    staged
        .token
        .update(StageRegistryPhase::Sealed)
        .expect("release publication tracking after restoration");
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    drop((other_parent, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn admitted_absolute_directory_accepts_the_volume_root() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let app_root = temporary.path().join("app");
    std::fs::create_dir(&app_root).expect("create app root");
    let volume_root = temporary
        .path()
        .ancestors()
        .last()
        .expect("temporary path volume root");
    assert!(volume_root.is_absolute());
    let session = acquire_test_root(&app_root);

    let root = session
        .admit_absolute_directory(volume_root)
        .expect("admit volume root");
    match session.admit_absolute_directory_authority_outside_root(volume_root) {
        AbsoluteDirectoryOutsideRootAdmission::Admitted(admitted) => drop(admitted),
        AbsoluteDirectoryOutsideRootAdmission::InsideRoot => {
            panic!("volume root is not inside the nested app root")
        }
        AbsoluteDirectoryOutsideRootAdmission::Unavailable(error) => {
            panic!("volume root authority unavailable: {error}")
        }
    }

    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

fn park_preservation_test_file(root: &Directory) -> ParkedFile {
    park_test_file(root, "record.bin", "record.preserved", b"payload")
}

fn park_test_file(root: &Directory, name: &str, park_name: &str, payload: &[u8]) -> ParkedFile {
    let file = root
        .open_file(&LeafName::new(name).expect("record leaf"))
        .expect("record capability");
    let revision = file.revision().expect("record revision");
    let digest: [u8; 32] = Sha256::digest(payload).into();
    let request = file.park_request(ExpectedFileContent::new(revision, digest));
    match root.park_file_as(
        request,
        LeafName::new(park_name).expect("preserved leaf"),
        SyncMode::Full,
    ) {
        FileParkOutcome::Parked(parked) => parked,
        FileParkOutcome::NoEffect { error, .. } => {
            panic!("preservation park had no effect: {error}")
        }
        FileParkOutcome::Preserved { error, .. } => {
            panic!("preservation park retained changed content: {error}")
        }
        FileParkOutcome::AppliedUnverified(obligation) => {
            panic!("preservation park was not verified: {}", obligation.error())
        }
    }
}

fn restored_file_park_obligation(
    root: &Directory,
    name: &str,
    park_name: &str,
    payload: &[u8],
) -> FileParkObligation {
    let name = LeafName::new(name).expect("record leaf");
    let park_name = LeafName::new(park_name).expect("park leaf");
    let file = root.open_file(&name).expect("record capability");
    let revision = file.revision().expect("record revision");
    let digest: [u8; 32] = Sha256::digest(payload).into();
    let request = file.park_request(ExpectedFileContent::new(revision, digest));
    let authority = root.authority().expect("root authority");
    let operation = authority.enter().expect("park operation");
    let cleanup =
        platform::open_parked_file(root.inner.handle(), name.as_os_str(), request.file.identity)
            .expect("retained cleanup handle");
    let token = authority
        .reserve_file_park(&operation, &request, park_name.clone(), cleanup)
        .expect("park reservation");
    let mut guard = authority
        .take_file_park(&operation, &token)
        .expect("park record");
    match platform::park_file_no_replace(
        root.inner.handle(),
        name.as_os_str(),
        &request.file.handle,
        request.file.identity,
        park_name.as_os_str(),
        &guard.record().cleanup,
        Flush::Full,
    ) {
        Ok(()) => {}
        Err(platform::ParkFileError::NoEffect(error)) => {
            panic!("test file park had no effect: {error}")
        }
        Err(platform::ParkFileError::AppliedUnverified(error)) => {
            panic!("test file park was unverified: {error}")
        }
    }
    {
        let record = guard.record_mut();
        platform::restore_parked_file(
            record.parent.inner.handle(),
            record.name.as_os_str(),
            &mut record.cleanup,
            record.identity,
            record.original_name.as_os_str(),
        )
        .expect("restore parked file");
    }
    drop(guard);
    drop(operation);
    FileParkObligation {
        error: io::Error::other("test restored park requires settlement"),
        request: Some(request),
        token,
        park_name,
        phase: FileParkPhase::RestoringRejectedReceipt,
        digest_verified: false,
        restored_proof_pause: None,
    }
}

#[test]
fn restored_park_refreshes_its_request_revision() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("current.bin"), b"current payload")
        .expect("current payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let obligation =
        restored_file_park_obligation(&root, "current.bin", "current.parked", b"current payload");
    let request = match obligation.reconcile() {
        FileParkResolution::NoEffect(request) => request,
        FileParkResolution::Parked(_) => panic!("restored file remained parked"),
        FileParkResolution::Preserved { error, .. } => {
            panic!("unchanged restored file was only preserved: {error}")
        }
        FileParkResolution::Indeterminate(obligation) => {
            panic!(
                "restored file remained indeterminate: {}",
                obligation.error()
            )
        }
    };
    let (file, revision, _) = request.into_parts();
    file.validate_revision(&revision)
        .expect("restored request carries the refreshed revision");
    drop((file, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn restored_park_preserves_stable_digest_drift_without_delete_authority() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("changed.bin"), b"original payload")
        .expect("original payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let obligation =
        restored_file_park_obligation(&root, "changed.bin", "changed.parked", b"original payload");
    std::fs::write(temporary.path().join("changed.bin"), b"modified payload")
        .expect("modified payload");
    let file = match obligation.reconcile() {
        FileParkResolution::Preserved { file, .. } => file,
        FileParkResolution::NoEffect(_) => {
            panic!("changed restored file returned deletion authority")
        }
        FileParkResolution::Parked(_) => panic!("changed restored file remained parked"),
        FileParkResolution::Indeterminate(obligation) => {
            panic!(
                "stable changed file remained indeterminate: {}",
                obligation.error()
            )
        }
    };
    assert_eq!(
        std::fs::read(temporary.path().join("changed.bin")).expect("preserved payload"),
        b"modified payload",
    );
    drop(file);
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn restored_park_retains_racing_content_until_a_stable_preservation_proof() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("racing.bin"), b"original payload")
        .expect("original payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let mut obligation =
        restored_file_park_obligation(&root, "racing.bin", "racing.parked", b"original payload");
    let hashed = Arc::new(std::sync::Barrier::new(2));
    let resume = Arc::new(std::sync::Barrier::new(2));
    obligation.restored_proof_pause = Some(RestoredFileProofPause {
        hashed: Arc::clone(&hashed),
        resume: Arc::clone(&resume),
    });
    let settlement = std::thread::spawn(move || obligation.reconcile());
    hashed.wait();
    std::fs::write(temporary.path().join("racing.bin"), b"modified payload")
        .expect("racing payload");
    resume.wait();
    let obligation = match settlement.join().expect("settlement thread") {
        FileParkResolution::Indeterminate(obligation) => obligation,
        FileParkResolution::NoEffect(_) => {
            panic!("racing restored file returned deletion authority")
        }
        FileParkResolution::Preserved { .. } => {
            panic!("racing restored file was classified from unequal receipts")
        }
        FileParkResolution::Parked(_) => panic!("racing restored file remained parked"),
    };
    let file = match obligation.reconcile() {
        FileParkResolution::Preserved { file, .. } => file,
        FileParkResolution::NoEffect(_) => {
            panic!("changed restored file returned deletion authority")
        }
        FileParkResolution::Indeterminate(obligation) => {
            panic!(
                "stable retry remained indeterminate: {}",
                obligation.error()
            )
        }
        FileParkResolution::Parked(_) => panic!("stable retry remained parked"),
    };
    drop(file);
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn restored_park_retains_share_locked_content_until_settlement() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("locked.bin"), b"original payload")
        .expect("original payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let obligation =
        restored_file_park_obligation(&root, "locked.bin", "locked.parked", b"original payload");

    std::fs::write(temporary.path().join("locked.bin"), b"modified payload")
        .expect_err("retained Windows cleanup authority must refuse a conflicting writer");
    match obligation.reconcile() {
        FileParkResolution::NoEffect(request) => drop(request),
        FileParkResolution::Preserved { error, .. } => {
            panic!("share-locked content unexpectedly drifted: {error}")
        }
        FileParkResolution::Indeterminate(obligation) => {
            panic!(
                "share-locked restored file remained indeterminate: {}",
                obligation.error()
            )
        }
        FileParkResolution::Parked(_) => panic!("restored file remained parked"),
    }
    assert_eq!(
        std::fs::read(temporary.path().join("locked.bin")).expect("share-locked payload"),
        b"original payload",
    );
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

fn park_test_directory(root: &Directory, name: &str, park_name: &str) -> ParkedDirectory {
    let directory = root
        .open_directory(&LeafName::new(name).expect("directory leaf"))
        .expect("directory capability");
    match directory.park_as(LeafName::new(park_name).expect("park leaf")) {
        DirectoryParkOutcome::Applied(parked) => parked,
        DirectoryParkOutcome::NoEffect { error, .. } => {
            panic!("directory park had no effect: {error}")
        }
        DirectoryParkOutcome::AppliedUnverified(obligation) => {
            panic!("directory park was not verified: {}", obligation.error())
        }
    }
}

fn create_test_directories(root: &Path, relative: &[&str]) {
    for path in relative {
        std::fs::create_dir(root.join(path)).expect("test directory");
    }
}

fn test_sealed_stage(root: &Directory, bytes: &[u8]) -> SealedStagedFile {
    let mut staged = match root.create_stage() {
        FileCreateOutcome::Created(staged) => staged,
        FileCreateOutcome::NoEffect(error) => panic!("stage creation failed: {error}"),
        FileCreateOutcome::AppliedUnverified(obligation) => {
            panic!("stage creation was not verified: {}", obligation.error())
        }
    };
    staged.write_all(bytes).expect("stage bytes");
    staged.seal_with_sync(SyncMode::Full).expect("sealed stage")
}

fn require_test_promotion(outcome: FilePromotionOutcome) -> FileCapability {
    match outcome {
        FilePromotionOutcome::Applied(file) => file,
        FilePromotionOutcome::NoEffect {
            error,
            item: staged,
        } => {
            assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
            panic!("stage promotion had no effect: {error}");
        }
        FilePromotionOutcome::AppliedUnverified(obligation) => {
            let initial_error = obligation.error().to_string();
            match (*obligation).reconcile() {
                FilePromotionResolution::Applied(file) => file,
                FilePromotionResolution::NoEffect(staged) => {
                    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
                    panic!("stage promotion reconciled to no effect: {initial_error}");
                }
                FilePromotionResolution::Indeterminate(obligation) => {
                    panic!(
                        "stage promotion remained indeterminate after reconciliation: {}; initial error: {initial_error}",
                        obligation.error()
                    )
                }
            }
        }
    }
}

fn test_file_move_obligation(
    file: FileCapability,
    destination: Directory,
    destination_name: &str,
    reported_success: bool,
) -> FileMoveObligation {
    let authority = file.parent.authority().expect("move authority");
    let destination_name = LeafName::new(destination_name).expect("destination leaf");
    let token = {
        let operation = authority.enter().expect("move reservation operation");
        MoveEffectToken::reserve(
            &authority,
            &operation,
            NamespaceLeaf {
                parent: file.parent.clone(),
                name: file.name.clone(),
            },
            NamespaceLeaf {
                parent: destination.clone(),
                name: destination_name.clone(),
            },
            None,
            Some(file.identity),
        )
        .expect("move effect reservation")
    };
    FileMoveObligation {
        error: io::Error::other("test move requires settlement"),
        file: Some(file),
        destination,
        destination_name,
        reported_success,
        token,
    }
}

fn claim_no_effect(receipt: FileMoveReceipt) -> FileCapability {
    match receipt.claim() {
        FileMoveReceiptOutcome::NoEffect(file) => file,
        FileMoveReceiptOutcome::Applied(_) => panic!("test move unexpectedly applied"),
        FileMoveReceiptOutcome::Pending(_) => panic!("test move remained pending"),
    }
}

#[test]
fn effect_owner_rejects_sibling_anchor_and_returns_the_move_carrier() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("first")).expect("first anchor");
    std::fs::create_dir(temporary.path().join("second")).expect("second anchor");
    std::fs::write(temporary.path().join("second/source.bin"), b"source").expect("source file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let first = root
        .open_directory(&LeafName::new("first").expect("first leaf"))
        .expect("first capability");
    let second = root
        .open_directory(&LeafName::new("second").expect("second leaf"))
        .expect("second capability");
    let first_owner = first.create_effect_owner().expect("first owner");
    let second_owner = second.create_effect_owner().expect("second owner");
    let file = second
        .open_file(&LeafName::new("source.bin").expect("source leaf"))
        .expect("source capability");
    let obligation = test_file_move_obligation(file, second.clone(), "target.bin", false);

    let failure = first_owner
        .retain_file_move(obligation)
        .expect_err("sibling owner must reject the move");
    assert_eq!(failure.error().kind(), io::ErrorKind::PermissionDenied);
    let (_, obligation) = failure.into_parts();
    let receipt = second_owner
        .retain_file_move(obligation)
        .expect("correct owner retains returned carrier");
    second_owner.settle().expect("settle returned carrier");
    let file = claim_no_effect(receipt);
    assert_eq!(file.read_bounded(16).expect("source bytes"), b"source");
    assert!(second_owner.require_settled().is_ok());

    drop((file, first_owner, second_owner, first, second, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn dropped_move_receipts_remain_owned_until_explicit_settlement() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    std::fs::write(temporary.path().join("domain/before.bin"), b"before").expect("before file");
    std::fs::write(temporary.path().join("domain/after.bin"), b"after").expect("after file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");

    let before = domain
        .open_file(&LeafName::new("before.bin").expect("before leaf"))
        .expect("before capability");
    let before = owner
        .retain_file_move(test_file_move_obligation(
            before,
            domain.clone(),
            "before-target.bin",
            false,
        ))
        .expect("retain before-terminal receipt");
    drop(before);
    assert!(owner.require_settled().is_err());
    owner.settle().expect("settle abandoned pending receipt");
    assert!(owner.require_settled().is_ok());

    let after = domain
        .open_file(&LeafName::new("after.bin").expect("after leaf"))
        .expect("after capability");
    let after = owner
        .retain_file_move(test_file_move_obligation(
            after,
            domain.clone(),
            "after-target.bin",
            false,
        ))
        .expect("retain after-terminal receipt");
    owner.settle().expect("produce terminal result");
    assert!(owner.require_settled().is_err());
    drop(after);
    assert!(owner.require_settled().is_err());
    owner.settle().expect("dispose abandoned terminal result");
    assert!(owner.require_settled().is_ok());

    drop((owner, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn settlement_extraction_preserves_barriers_capacity_and_receipt_abandonment() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    for index in 0..MAX_EFFECTS_PER_OWNER {
        std::fs::write(
            temporary
                .path()
                .join("domain")
                .join(format!("source-{index}.bin")),
            b"source",
        )
        .expect("unique source file");
    }
    std::fs::write(
        temporary.path().join("domain/overflow-source.bin"),
        b"overflow source",
    )
    .expect("overflow source file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    let first_file = domain
        .open_file(&LeafName::new("source-0.bin").expect("source leaf"))
        .expect("source capability");
    let first = owner
        .retain_file_move(test_file_move_obligation(
            first_file,
            domain.clone(),
            "first-target.bin",
            false,
        ))
        .expect("retain first move");
    let extracted = Arc::new(std::sync::Barrier::new(2));
    let resume = Arc::new(std::sync::Barrier::new(2));
    *owner
        .state
        .settlement_pause
        .lock()
        .expect("settlement pause") = Some(EffectOwnerSettlementPause {
        extracted: extracted.clone(),
        resume: resume.clone(),
    });
    let settling_owner = owner.clone();
    let settlement = std::thread::spawn(move || settling_owner.settle());
    extracted.wait();

    assert!(owner.has_pending());
    assert_eq!(
        owner
            .require_settled()
            .expect_err("in-flight settlement remains pending")
            .kind(),
        io::ErrorKind::WouldBlock,
    );
    assert_eq!(
        owner
            .settle()
            .expect_err("a second settlement cannot overtake the first")
            .kind(),
        io::ErrorKind::WouldBlock,
    );
    let authority = owner.state.authority.upgrade().expect("owner authority");
    {
        let state = authority.operations.lock().expect("operation state");
        assert!(
            state
                .active_effect_owners
                .get(&owner.state.id)
                .is_some_and(|active| Arc::ptr_eq(active, &owner.state))
        );
    }

    let mut queued = Vec::with_capacity(MAX_EFFECTS_PER_OWNER - 1);
    for index in 1..MAX_EFFECTS_PER_OWNER {
        let file = domain
            .open_file(&LeafName::new(format!("source-{index}.bin")).expect("source leaf"))
            .expect("source capability");
        queued.push(
            owner
                .retain_file_move(test_file_move_obligation(
                    file,
                    domain.clone(),
                    &format!("queued-target-{index}.bin"),
                    false,
                ))
                .expect("in-flight capacity retains only the remaining permits"),
        );
    }
    let overflow_file = domain
        .open_file(&LeafName::new("overflow-source.bin").expect("source leaf"))
        .expect("overflow source capability");
    let failure = owner
        .retain_file_move(test_file_move_obligation(
            overflow_file,
            domain.clone(),
            "overflow-target.bin",
            false,
        ))
        .expect_err("in-flight effects count toward owner capacity");
    assert_eq!(failure.error().kind(), io::ErrorKind::WouldBlock);
    let (_, mut overflow) = failure.into_parts();
    let overflow_file = overflow.file.take().expect("returned overflow file");
    let operation = authority.enter().expect("overflow settlement operation");
    overflow
        .token
        .settle(&operation)
        .expect("settle returned overflow token");
    drop((operation, overflow_file, overflow));

    drop(first);
    for receipt in queued {
        drop(receipt);
    }
    resume.wait();
    settlement
        .join()
        .expect("settlement thread")
        .expect("first settlement");
    assert!(owner.has_pending());
    {
        let records = owner.state.effects.lock().expect("owner records");
        assert!(!records.settling);
        assert_eq!(records.in_flight, 0);
        assert_eq!(records.effects.len(), MAX_EFFECTS_PER_OWNER - 1);
    }
    owner.settle().expect("settle queued abandoned receipts");
    assert!(owner.require_settled().is_ok());

    drop((authority, owner, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn live_pending_or_terminal_move_receipt_blocks_drain_until_claimed() {
    for (case, terminal) in [("pending", false), ("terminal", true)] {
        let temporary = crate::test_tempdir().expect("temporary root");
        std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
        std::fs::write(temporary.path().join("domain/source.bin"), b"source").expect("source file");
        let session = acquire_test_root(temporary.path());
        let root = session.root().expect("root capability");
        let domain = root
            .open_directory(&LeafName::new("domain").expect("domain leaf"))
            .expect("domain capability");
        let owner = domain.create_effect_owner().expect("effect owner");
        let file = domain
            .open_file(&LeafName::new("source.bin").expect("source leaf"))
            .expect("source capability");
        let receipt = owner
            .retain_file_move(test_file_move_obligation(
                file,
                domain.clone(),
                "target.bin",
                false,
            ))
            .expect("retain move");
        if terminal {
            owner.settle().expect("produce terminal result");
        }
        drop((owner, domain, root));

        let refusal = match session.revoke() {
            RootRevokeOutcome::Refused(failure) => failure,
            outcome => panic!("live {case} receipt did not block revocation: {outcome:?}"),
        };
        assert_eq!(refusal.error().kind(), io::ErrorKind::WouldBlock, "{case}");
        let file = claim_no_effect(receipt);
        assert_eq!(
            file.read_bounded(16).expect("source bytes"),
            b"source",
            "{case}"
        );
        drop(file);
        assert!(
            matches!(refusal.retry(), RootRevokeOutcome::Revoked),
            "{case}"
        );
    }
}

#[test]
fn dropped_terminal_move_receipt_is_reclaimed_during_drain() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    std::fs::write(temporary.path().join("domain/source.bin"), b"source").expect("source file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    let file = domain
        .open_file(&LeafName::new("source.bin").expect("source leaf"))
        .expect("source capability");
    let receipt = owner
        .retain_file_move(test_file_move_obligation(
            file,
            domain.clone(),
            "target.bin",
            false,
        ))
        .expect("retain move");
    owner.settle().expect("produce terminal result");
    drop(receipt);
    assert!(owner.require_settled().is_err());
    drop((owner, domain, root));

    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn live_empty_effect_owner_blocks_terminal_drain_until_dropped() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    assert!(owner.require_settled().is_ok());
    drop((domain, root));

    let refusal = match session.revoke() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("live empty owner did not block revocation: {outcome:?}"),
    };
    assert_eq!(refusal.error().kind(), io::ErrorKind::WouldBlock);
    drop(owner);
    assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
}

#[test]
fn raw_file_and_directory_parks_refuse_drain_until_settled() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("record.bin"), b"payload").expect("test file");
    std::fs::create_dir(temporary.path().join("folder")).expect("test directory");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked_file = park_preservation_test_file(&root);
    let parked_directory = park_test_directory(&root, "folder", "folder.parked");
    drop(root);

    let file_refusal = match session.revoke() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("raw file park did not refuse revocation: {outcome:?}"),
    };
    assert_eq!(file_refusal.error().kind(), io::ErrorKind::WouldBlock);
    parked_file
        .acknowledge_preserved()
        .expect("settle raw file park");

    let directory_refusal = match file_refusal.retry() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("raw directory park did not refuse revocation: {outcome:?}"),
    };
    assert_eq!(directory_refusal.error().kind(), io::ErrorKind::WouldBlock);
    let directory = match parked_directory.restore() {
        DirectoryRestoreOutcome::Applied(directory) => directory,
        DirectoryRestoreOutcome::NoEffect { error, .. } => {
            panic!("raw directory restore had no effect: {error}")
        }
        DirectoryRestoreOutcome::AppliedUnverified(obligation) => {
            panic!(
                "raw directory restore was not verified: {}",
                obligation.error()
            )
        }
    };
    drop(directory);
    assert!(matches!(
        directory_refusal.retry(),
        RootRevokeOutcome::Revoked
    ));
}

#[test]
fn effect_owner_removes_a_nonempty_parked_directory_tree() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(
        temporary.path(),
        &[
            "domain",
            "domain/victim",
            "domain/victim/nested",
            "domain/victim/nested/deeper",
            "domain/uncertain",
            "domain/uncertain/nested",
        ],
    );
    std::fs::write(
        temporary
            .path()
            .join("domain/victim/nested/deeper/payload.bin"),
        b"payload",
    )
    .expect("nested payload");
    std::fs::write(
        temporary.path().join("domain/uncertain/nested/payload.bin"),
        b"payload",
    )
    .expect("uncertain payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    let parked = park_test_directory(&domain, "victim", "victim.deleted");
    let uncertain = park_test_directory(&domain, "uncertain", "uncertain.deleted");

    owner
        .retain_parked_directory_tree_removal(RetainedDirectoryTreeRemoval::new(parked))
        .expect("retain tree removal");
    owner
        .retain_directory_tree_removal(DirectoryTreeRemovalObligation {
            error: io::Error::other("test tree removal requires reconciliation"),
            parked: Some(uncertain),
        })
        .expect("retain indeterminate tree removal");
    owner.settle().expect("settle tree removal");
    owner.require_settled().expect("tree removal settled");
    assert!(!temporary.path().join("domain/victim").exists());
    assert!(!temporary.path().join("domain/victim.deleted").exists());
    assert!(!temporary.path().join("domain/uncertain").exists());
    assert!(!temporary.path().join("domain/uncertain.deleted").exists());

    drop((owner, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn parked_tree_removal_preserves_the_recreated_canonical_binding() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(temporary.path(), &["victim", "victim/nested"]);
    std::fs::write(temporary.path().join("victim/nested/old.bin"), b"old").expect("old payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "victim", "victim.deleted");
    std::fs::create_dir(temporary.path().join("victim")).expect("replacement canonical root");
    std::fs::write(temporary.path().join("victim/new.bin"), b"new")
        .expect("replacement canonical payload");

    assert!(matches!(
        parked.remove_tree(),
        DirectoryTreeRemovalOutcome::Removed
    ));
    assert_eq!(
        std::fs::read(temporary.path().join("victim/new.bin"))
            .expect("replacement canonical payload"),
        b"new",
    );
    assert!(!temporary.path().join("victim.deleted").exists());

    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn tree_removal_obligation_finishes_a_partially_cleared_root() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(temporary.path(), &["victim", "victim/nested"]);
    std::fs::write(temporary.path().join("victim/removed.bin"), b"removed").expect("first payload");
    std::fs::write(
        temporary.path().join("victim/nested/retained.bin"),
        b"retained",
    )
    .expect("second payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "victim", "victim.deleted");
    std::fs::remove_file(temporary.path().join("victim.deleted/removed.bin"))
        .expect("simulate partial tree removal");
    let obligation = DirectoryTreeRemovalObligation {
        error: io::Error::other("test tree removal stopped after partial progress"),
        parked: Some(parked),
    };

    assert!(matches!(
        obligation.reconcile(),
        DirectoryTreeRemovalResolution::Removed
    ));
    assert!(!temporary.path().join("victim.deleted").exists());

    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn parked_tree_destination_case_equivalent_collision_is_no_effect() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(temporary.path(), &["victim", "victim/nested"]);
    std::fs::create_dir(temporary.path().join("VICTIM.DELETED"))
        .expect("case-equivalent collision");
    std::fs::write(
        temporary.path().join("VICTIM.DELETED/replacement.bin"),
        b"replacement",
    )
    .expect("collision payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let directory = root
        .open_directory(&LeafName::new("victim").expect("victim leaf"))
        .expect("victim capability");
    let park_name = LeafName::new("victim.deleted").expect("park leaf");
    assert!(leaf_names_equivalent(
        park_name.as_os_str(),
        OsStr::new("VICTIM.DELETED"),
    ));

    let directory = match directory.park_as(park_name) {
        DirectoryParkOutcome::NoEffect {
            item: directory, ..
        } => directory,
        outcome => panic!("case-equivalent destination was not preserved: {outcome:?}"),
    };
    assert_eq!(
        std::fs::read(temporary.path().join("VICTIM.DELETED/replacement.bin"))
            .expect("collision payload"),
        b"replacement",
    );
    directory
        .entries(1)
        .expect("source directory remains admitted");

    drop((directory, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn parked_tree_removal_unlinks_links_without_following_them() {
    use std::os::unix::fs::symlink;

    let temporary = crate::test_tempdir().expect("temporary root");
    let external = crate::test_tempdir().expect("external directory");
    std::fs::write(external.path().join("sentinel.bin"), b"external").expect("external sentinel");
    create_test_directories(temporary.path(), &["victim", "victim/nested"]);
    symlink(
        external.path(),
        temporary.path().join("victim/nested/external"),
    )
    .expect("external directory link");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "victim", "victim.deleted");

    assert!(matches!(
        parked.remove_tree(),
        DirectoryTreeRemovalOutcome::Removed
    ));
    assert_eq!(
        std::fs::read(external.path().join("sentinel.bin")).expect("external sentinel"),
        b"external",
    );

    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn parked_tree_removal_leaves_the_other_names_of_its_files() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(temporary.path(), &["victim", "victim/mods"]);
    let other = temporary.path().join("other.jar");
    std::fs::write(&other, b"shared").expect("shared file");
    std::fs::hard_link(&other, temporary.path().join("victim/mods/linked.jar"))
        .expect("second name");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "victim", "victim.deleted");

    assert!(matches!(
        parked.remove_tree(),
        DirectoryTreeRemovalOutcome::Removed
    ));
    assert!(!temporary.path().join("victim.deleted").exists());
    assert_eq!(std::fs::read(&other).expect("other name"), b"shared");

    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn parked_tree_removal_preserves_a_replacement_root_binding() {
    let temporary = crate::test_tempdir().expect("temporary root");
    create_test_directories(temporary.path(), &["victim", "victim/nested"]);
    std::fs::write(
        temporary.path().join("victim/nested/original.bin"),
        b"original",
    )
    .expect("original payload");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_test_directory(&root, "victim", "victim.deleted");
    std::fs::rename(
        temporary.path().join("victim.deleted"),
        temporary.path().join("victim.moved"),
    )
    .expect("move parked tree out of its binding");
    std::fs::create_dir(temporary.path().join("victim.deleted")).expect("replacement root");
    std::fs::write(
        temporary.path().join("victim.deleted/replacement.bin"),
        b"replacement",
    )
    .expect("replacement payload");

    let obligation = match parked.remove_tree() {
        DirectoryTreeRemovalOutcome::Indeterminate(obligation) => obligation,
        outcome => panic!("replacement root was not retained as uncertain: {outcome:?}"),
    };
    assert_eq!(
        std::fs::read(temporary.path().join("victim.deleted/replacement.bin"))
            .expect("replacement payload"),
        b"replacement",
    );
    assert_eq!(
        std::fs::read(temporary.path().join("victim.moved/nested/original.bin"))
            .expect("original payload"),
        b"original",
    );

    std::fs::remove_file(temporary.path().join("victim.deleted/replacement.bin"))
        .expect("remove replacement payload");
    std::fs::remove_dir(temporary.path().join("victim.deleted")).expect("remove replacement root");
    std::fs::rename(
        temporary.path().join("victim.moved"),
        temporary.path().join("victim.deleted"),
    )
    .expect("restore parked tree binding");
    assert!(matches!(
        obligation.reconcile(),
        DirectoryTreeRemovalResolution::Removed
    ));
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn bounded_tree_removal_can_be_retained_and_retried() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let mut nested = temporary.path().join("victim");
    std::fs::create_dir(&nested).expect("tree root");
    for _ in 0..=platform::MAX_TREE_CLEAR_DEPTH {
        nested.push("d");
        std::fs::create_dir(&nested).expect("nested bounded directory");
    }
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let owner = root.create_effect_owner().expect("effect owner");
    let parked = park_test_directory(&root, "victim", "victim.deleted");
    let obligation = match parked.remove_tree() {
        DirectoryTreeRemovalOutcome::Indeterminate(obligation) => obligation,
        outcome => panic!("over-depth tree was not retained as uncertain: {outcome:?}"),
    };
    assert!(temporary.path().join("victim.deleted").exists());
    owner
        .retain_directory_tree_removal(obligation)
        .expect("retain bounded tree obligation");

    drop((owner, root));
    let refusal = match session.revoke() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("unresolved tree removal did not refuse drain: {outcome:?}"),
    };
    assert!(temporary.path().join("victim.deleted").exists());

    let deepest = (0..=platform::MAX_TREE_CLEAR_DEPTH)
        .fold(temporary.path().join("victim.deleted"), |path, _| {
            path.join("d")
        });
    std::fs::remove_dir(&deepest).expect("trim over-depth tree");
    assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
    assert!(!temporary.path().join("victim.deleted").exists());
}

#[test]
fn raw_applied_directory_create_refuses_drain_until_reconciled() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let authority = session.authority.clone();
    let name = LeafName::new("created").expect("created leaf");
    let operation = authority.enter().expect("directory create operation");
    let (token, created) = create_before_attachment(&operation, &root, &name);
    attach_created(&authority, &token, created);
    let obligation = DirectoryCreateObligation {
        error: io::Error::other("test directory create requires settlement"),
        token,
    };
    drop((operation, root));

    let refusal = match session.revoke() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("raw directory create did not refuse revocation: {outcome:?}"),
    };
    assert_eq!(refusal.error().kind(), io::ErrorKind::WouldBlock);
    let directory = match obligation.reconcile() {
        DirectoryCreateResolution::Created(directory) => directory,
        DirectoryCreateResolution::Indeterminate(_) => {
            panic!("raw directory create remained indeterminate")
        }
    };
    drop((directory, authority));
    assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
}

#[test]
fn raw_live_stage_refuses_drain_and_remains_discardable() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let mut staged = match root.create_stage() {
        FileCreateOutcome::Created(staged) => staged,
        FileCreateOutcome::NoEffect(error) => panic!("stage creation failed: {error}"),
        FileCreateOutcome::AppliedUnverified(obligation) => {
            panic!("stage creation was not verified: {}", obligation.error())
        }
    };
    staged.write_all(b"pending").expect("stage bytes");
    drop(root);

    let refusal = match session.revoke() {
        RootRevokeOutcome::Refused(failure) => failure,
        outcome => panic!("raw live stage did not refuse revocation: {outcome:?}"),
    };
    assert_eq!(refusal.error().kind(), io::ErrorKind::WouldBlock);
    assert!(matches!(staged.discard(), StageDiscardOutcome::Discarded));
    assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
}

#[test]
fn dropped_owner_preserves_unclassified_directory_create_at_drain() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let owner = root.create_effect_owner().expect("effect owner");
    let authority = session.authority.clone();
    let name = LeafName::new("preserved-directory").expect("preserved leaf");
    let operation = authority.enter().expect("directory create operation");
    let (token, created) = create_before_attachment(&operation, &root, &name);
    attach_created(&authority, &token, created);
    authority.state().unwrap().directory_create(&token).phase =
        DirectoryCreateEffectPhase::CreatedUnclassified;
    owner
        .retain_directory_create_preservation(DirectoryCreatePreservation { token })
        .expect("retain directory preservation");
    drop((operation, authority, owner, root));

    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert!(temporary.path().join("preserved-directory").is_dir());
}

#[test]
fn effect_owner_settlement_is_fifo_and_stops_at_first_unresolved_move() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    std::fs::write(temporary.path().join("domain/first.bin"), b"first").expect("first file");
    std::fs::write(temporary.path().join("domain/second.bin"), b"second").expect("second file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    let first_file = domain
        .open_file(&LeafName::new("first.bin").expect("first leaf"))
        .expect("first capability");
    let second_file = domain
        .open_file(&LeafName::new("second.bin").expect("second leaf"))
        .expect("second capability");
    let first = owner
        .retain_file_move(test_file_move_obligation(
            first_file,
            domain.clone(),
            "first-target.bin",
            true,
        ))
        .expect("retain first move");
    let second = owner
        .retain_file_move(test_file_move_obligation(
            second_file,
            domain.clone(),
            "second-target.bin",
            false,
        ))
        .expect("retain second move");

    owner.settle().expect("first FIFO settlement");
    {
        let records = owner.state.effects.lock().expect("owner records");
        assert!(matches!(
            records.effects.get(&first.id),
            Some(OwnedEffect::FileMove(OwnedReceipt {
                state: Owned::Pending(_),
                ..
            }))
        ));
        assert!(matches!(
            records.effects.get(&second.id),
            Some(OwnedEffect::FileMove(OwnedReceipt {
                state: Owned::Pending(_),
                ..
            }))
        ));
    }
    {
        let mut records = owner.state.effects.lock().expect("owner records");
        let Some(OwnedEffect::FileMove(OwnedReceipt {
            state: Owned::Pending(obligation),
            ..
        })) = records.effects.get_mut(&first.id)
        else {
            panic!("first move remains pending")
        };
        obligation.reported_success = false;
    }
    owner.settle().expect("second FIFO settlement");
    let first_file = claim_no_effect(first);
    let second_file = claim_no_effect(second);
    assert!(owner.require_settled().is_ok());

    drop((first_file, second_file, owner, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn effect_owner_counts_are_bounded_and_dead_handles_release_capacity() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let mut owners = (0..MAX_EFFECT_OWNERS)
        .map(|_| domain.create_effect_owner().expect("bounded effect owner"))
        .collect::<Vec<_>>();
    let error = domain
        .create_effect_owner()
        .expect_err("owner capacity must apply backpressure");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    owners.pop();
    owners.push(
        domain
            .create_effect_owner()
            .expect("dead owner handle releases capacity"),
    );

    drop((owners, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn effect_and_terminal_result_counts_share_one_bounded_capacity() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("domain")).expect("domain anchor");
    for index in 0..MAX_EFFECTS_PER_OWNER {
        std::fs::write(
            temporary
                .path()
                .join("domain")
                .join(format!("source-{index}.bin")),
            b"source",
        )
        .expect("unique source file");
    }
    std::fs::write(
        temporary.path().join("domain/overflow-source.bin"),
        b"overflow source",
    )
    .expect("overflow source file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let domain = root
        .open_directory(&LeafName::new("domain").expect("domain leaf"))
        .expect("domain capability");
    let owner = domain.create_effect_owner().expect("effect owner");
    let mut receipts = Vec::with_capacity(MAX_EFFECTS_PER_OWNER);
    for index in 0..MAX_EFFECTS_PER_OWNER {
        let source_name = LeafName::new(format!("source-{index}.bin")).expect("unique source leaf");
        let file = domain.open_file(&source_name).expect("source capability");
        receipts.push(
            owner
                .retain_file_move(test_file_move_obligation(
                    file,
                    domain.clone(),
                    &format!("target-{index}.bin"),
                    false,
                ))
                .expect("bounded retained move"),
        );
    }
    let overflow_file = domain
        .open_file(&LeafName::new("overflow-source.bin").expect("overflow source leaf"))
        .expect("overflow source capability");
    let failure = owner
        .retain_file_move(test_file_move_obligation(
            overflow_file,
            domain.clone(),
            "overflow-target.bin",
            false,
        ))
        .expect_err("effect capacity must apply backpressure");
    let (error, mut overflow) = failure.into_parts();
    let error_kind = error.kind();
    let overflow_file = overflow.file.take().expect("returned overflow file");
    let authority = overflow_file
        .parent
        .authority()
        .expect("overflow authority");
    let operation = authority.enter().expect("overflow settlement operation");
    overflow
        .token
        .settle(&operation)
        .expect("settle returned overflow token");
    drop((operation, overflow_file, overflow));

    owner.settle().expect("settle bounded effects");
    assert!(owner.require_settled().is_err());
    for receipt in receipts {
        drop(claim_no_effect(receipt));
    }
    assert!(owner.require_settled().is_ok());
    assert_eq!(error_kind, io::ErrorKind::WouldBlock);

    drop((owner, domain, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn leaf_names_are_exact_single_components() {
    for value in ["", ".", "..", "nested/name"] {
        assert!(LeafName::new(value).is_err());
    }
    assert!(LeafName::new("state.json").is_ok());
}

#[test]
fn a_second_root_session_fails_without_waiting() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let first = acquire_test_root(temporary.path());
    assert!(matches!(
        RootSession::acquire(temporary.path()),
        RootSessionAcquireOutcome::NoEffect(RootSessionError::Busy)
    ));
    drop(first);
    drop(acquire_test_root(temporary.path()));
}

#[test]
fn file_capabilities_compare_private_physical_identity() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("first.bin"), b"first").expect("first file");
    std::fs::write(temporary.path().join("second.bin"), b"second").expect("second file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let first = root
        .open_file(&LeafName::new("first.bin").expect("first leaf"))
        .expect("first capability");
    let first_again = root
        .open_file(&LeafName::new("first.bin").expect("first leaf"))
        .expect("second first capability");
    let second = root
        .open_file(&LeafName::new("second.bin").expect("second leaf"))
        .expect("second capability");

    assert!(first.could_be_same_file(&first_again));
    assert!(!first.could_be_same_file(&second));
    assert!(first.same_file(&first_again).expect("same-file proof"));
    assert!(!first.same_file(&second).expect("distinct-file proof"));

    std::fs::hard_link(
        temporary.path().join("first.bin"),
        temporary.path().join("alias.bin"),
    )
    .expect("hard-link original");
    assert!(first.could_be_same_file(&first_again));
    assert!(first.same_file(&first_again).is_err());
    assert!(first.same_file(&second).is_err());
    drop((root, first, first_again, second));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn move_topology_never_reclassifies_reported_success_as_no_effect() {
    assert_eq!(
        classify_move_topology(
            true,
            Some(platform::BindingState::Exact),
            Some(platform::BindingState::Absent),
        ),
        MoveTopology::Indeterminate,
    );
    assert_eq!(
        classify_move_topology(
            false,
            Some(platform::BindingState::Exact),
            Some(platform::BindingState::Absent),
        ),
        MoveTopology::NoEffect,
    );
    assert_eq!(
        classify_move_topology(
            true,
            Some(platform::BindingState::Absent),
            Some(platform::BindingState::Exact),
        ),
        MoveTopology::Applied,
    );
}

#[test]
fn unsettled_move_is_valid_pending_state_and_settlement_restores_drainability() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let authority = session.authority.clone();
    let mut token = {
        let operation = authority.enter().expect("move reservation operation");
        MoveEffectToken::reserve(
            &authority,
            &operation,
            NamespaceLeaf {
                parent: session.root().expect("source parent"),
                name: LeafName::new("source.bin").expect("source leaf"),
            },
            NamespaceLeaf {
                parent: session.root().expect("destination parent"),
                name: LeafName::new("destination.bin").expect("destination leaf"),
            },
            None,
            None,
        )
        .expect("move effect reservation")
    };
    {
        let state = authority.operations.lock().expect("operation state");
        assert_eq!(state.outstanding_effects, 1);
        assert_eq!(state.moves.len(), 1);
        assert!(state.moves.contains_key(&token.id));
        assert_eq!(state.phase, AUTHORITY_LIVE);
    }
    let error = authority
        .begin_terminal_drain()
        .expect_err("unsettled move blocks terminal drain");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(
        authority.operations.lock().expect("operation state").phase,
        AUTHORITY_LIVE,
    );
    {
        let operation = authority.enter().expect("move settlement operation");
        token.settle(&operation).expect("settle move effect");
    }
    {
        let state = authority.operations.lock().expect("operation state");
        assert_eq!(state.outstanding_effects, 0);
        assert!(state.moves.is_empty());
    }
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn file_move_is_no_replace_and_collision_is_no_effect() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("source")).expect("source directory");
    std::fs::create_dir(temporary.path().join("destination")).expect("destination directory");
    std::fs::write(temporary.path().join("source/moved.bin"), b"moved").expect("moved source");
    std::fs::write(temporary.path().join("source/collision.bin"), b"source")
        .expect("collision source");
    std::fs::write(
        temporary.path().join("destination/collision.bin"),
        b"destination",
    )
    .expect("collision destination");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let source = root
        .open_directory(&LeafName::new("source").expect("source leaf"))
        .expect("source capability");
    let destination = root
        .open_directory(&LeafName::new("destination").expect("destination leaf"))
        .expect("destination capability");

    let moved = source
        .open_file(&LeafName::new("moved.bin").expect("moved leaf"))
        .expect("moved capability");
    let moved = match moved.move_no_replace(
        &destination,
        &LeafName::new("published.bin").expect("published leaf"),
    ) {
        FileMoveOutcome::Applied(file) => file,
        FileMoveOutcome::NoEffect { error, .. } => panic!("move had no effect: {error}"),
        FileMoveOutcome::AppliedUnverified(obligation) => {
            panic!("move was indeterminate: {}", obligation.error())
        }
    };
    assert_eq!(moved.read_bounded(16).expect("moved bytes"), b"moved");

    let collision = source
        .open_file(&LeafName::new("collision.bin").expect("collision leaf"))
        .expect("collision source capability");
    match collision.move_no_replace(
        &destination,
        &LeafName::new("collision.bin").expect("collision leaf"),
    ) {
        FileMoveOutcome::NoEffect { item: file, .. } => {
            assert_eq!(file.read_bounded(16).expect("source bytes"), b"source");
        }
        FileMoveOutcome::Applied(_) => panic!("collision replaced its destination"),
        FileMoveOutcome::AppliedUnverified(obligation) => {
            panic!("collision was indeterminate: {}", obligation.error())
        }
    }
    assert_eq!(
        std::fs::read(temporary.path().join("destination/collision.bin"))
            .expect("destination bytes"),
        b"destination"
    );
    drop((root, source, destination, moved));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn file_move_parent_barrier_failures_retain_receipt_until_reconciled() {
    for fail_source in [false, true] {
        let temporary = crate::test_tempdir().expect("temporary root");
        std::fs::create_dir(temporary.path().join("source")).unwrap();
        std::fs::create_dir(temporary.path().join("destination")).unwrap();
        std::fs::write(temporary.path().join("source/payload.bin"), b"payload").unwrap();
        let session = acquire_test_root(temporary.path());
        let root = session.root().unwrap();
        let source = root
            .open_directory(&LeafName::new("source").unwrap())
            .unwrap();
        let destination = root
            .open_directory(&LeafName::new("destination").unwrap())
            .unwrap();
        let owner = root.create_effect_owner().unwrap();
        let file = source
            .open_file(&LeafName::new("payload.bin").unwrap())
            .unwrap();
        let original_identity = file.identity;
        let failures = if fail_source {
            vec![Ok(()), Err(io::ErrorKind::Other)]
        } else {
            vec![Err(io::ErrorKind::Other)]
        };
        let obligation = {
            let _fault =
                platform::install_publication_directory_sync_test_outcomes(failures.clone());
            match file.move_no_replace(&destination, &LeafName::new("published.bin").unwrap()) {
                FileMoveOutcome::AppliedUnverified(obligation) => obligation,
                outcome => panic!("failed parent barrier became terminal: {outcome:?}"),
            }
        };
        assert!(!temporary.path().join("source/payload.bin").exists());
        assert_eq!(
            std::fs::read(temporary.path().join("destination/published.bin")).unwrap(),
            b"payload"
        );
        let receipt = owner.retain_file_move(obligation).unwrap();
        {
            let _fault = platform::install_publication_directory_sync_test_outcomes(failures);
            owner.settle().unwrap();
        }
        let receipt = match receipt.claim() {
            FileMoveReceiptOutcome::Pending(receipt) => receipt,
            outcome => panic!("repeated parent barrier failure became terminal: {outcome:?}"),
        };
        assert!(owner.require_settled().is_err());

        owner.settle().unwrap();
        let moved = match receipt.claim() {
            FileMoveReceiptOutcome::Applied(file) => file,
            outcome => panic!("successful parent barriers did not settle: {outcome:?}"),
        };
        assert!(moved.identity == original_identity);
        assert_eq!(moved.read_bounded(7).unwrap(), b"payload");
        assert!(!temporary.path().join("source/payload.bin").exists());
        assert!(owner.require_settled().is_ok());
        drop((moved, owner, source, destination, root));
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    }
}

#[cfg(unix)]
#[test]
fn ordered_parking_still_requires_the_removal_flush() {
    let temporary = crate::test_tempdir().unwrap();
    std::fs::write(temporary.path().join("record"), b"proof").unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let owner = root.create_effect_owner().unwrap();
    let name = LeafName::new("record").unwrap();
    let file = root.open_file(&name).unwrap();
    let content =
        ExpectedFileContent::new(file.revision().unwrap(), Sha256::digest(b"proof").into());
    {
        let _fault = platform::install_publication_directory_sync_test_outcomes([
            Ok(()),
            Err(io::ErrorKind::Other),
        ]);
        let FileParkOutcome::Parked(parked) =
            root.park_file_with_sync(file.park_request(content), SyncMode::Before(&root))
        else {
            panic!("ordered parking failed")
        };
        let FileRemovalOutcome::AppliedUnverified(obligation) = parked.remove() else {
            panic!("failed removal flush must retain recovery authority")
        };
        owner.retain_file_removal(obligation).unwrap();
    }
    owner.settle().unwrap();
    assert!(matches!(root.open_file(&name), Err(error) if error.kind() == io::ErrorKind::NotFound));
    drop((owner, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn ordered_directory_move_retains_a_failed_parent_sync_until_reconciled() {
    let temporary = crate::test_tempdir().unwrap();
    std::fs::create_dir_all(temporary.path().join("bucket/slot")).unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let owner = root.create_effect_owner().unwrap();
    let bucket = root
        .open_directory(&LeafName::new("bucket").unwrap())
        .unwrap();
    let slot = bucket
        .open_directory(&LeafName::new("slot").unwrap())
        .unwrap();
    let identity = slot.identity().unwrap();
    let receipt = {
        let _fault = platform::install_publication_directory_sync_test_outcomes([
            Err(io::ErrorKind::Interrupted),
            Ok(()),
            Err(io::ErrorKind::Other),
        ]);
        let name = LeafName::new("published").unwrap();
        match slot.move_no_replace_with_sync(&root, &name, SyncMode::Before(&bucket)) {
            DirectoryMoveOutcome::AppliedUnverified(obligation) => {
                owner.retain_directory_move(obligation).unwrap()
            }
            outcome => panic!("failed source sync became terminal: {outcome:?}"),
        }
    };
    owner.settle().unwrap();
    let DirectoryMoveReceiptOutcome::Applied(moved) = receipt.claim() else {
        panic!("directory move did not settle");
    };
    assert_eq!(moved.identity().unwrap(), identity);
    drop((moved, bucket, owner, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn directory_move_is_no_replace_and_collision_is_no_effect() {
    let temporary = crate::test_tempdir().expect("temporary root");
    for relative in [
        "source",
        "destination",
        "source/moved",
        "source/collision",
        "destination/collision",
    ] {
        std::fs::create_dir(temporary.path().join(relative)).expect("test directory");
    }
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let source = root
        .open_directory(&LeafName::new("source").expect("source leaf"))
        .expect("source capability");
    let destination = root
        .open_directory(&LeafName::new("destination").expect("destination leaf"))
        .expect("destination capability");

    let moved = source
        .open_directory(&LeafName::new("moved").expect("moved leaf"))
        .expect("moved capability");
    let moved = match moved.move_no_replace(
        &destination,
        &LeafName::new("published").expect("published leaf"),
    ) {
        DirectoryMoveOutcome::Applied(directory) => directory,
        DirectoryMoveOutcome::NoEffect { error, .. } => {
            panic!("directory move had no effect: {error}")
        }
        DirectoryMoveOutcome::AppliedUnverified(obligation) => {
            panic!("directory move was indeterminate: {}", obligation.error())
        }
    };
    moved.entries(1).expect("moved directory remains admitted");

    let collision = source
        .open_directory(&LeafName::new("collision").expect("collision leaf"))
        .expect("collision source capability");
    match collision.move_no_replace(
        &destination,
        &LeafName::new("collision").expect("collision leaf"),
    ) {
        DirectoryMoveOutcome::NoEffect {
            item: directory, ..
        } => {
            directory.entries(1).expect("source remains admitted");
        }
        DirectoryMoveOutcome::Applied(_) => panic!("collision replaced its destination"),
        DirectoryMoveOutcome::AppliedUnverified(obligation) => {
            panic!("collision was indeterminate: {}", obligation.error())
        }
    }
    assert!(temporary.path().join("destination/collision").is_dir());
    drop((root, source, destination, moved));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn retained_root_lease_rejects_a_new_hardlink_before_identity_read() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let canary = temporary.path().join("canary.bin");
    std::fs::write(&canary, b"preserve me").expect("canary");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let identity = root.identity().expect("original root identity");
    let alias = temporary.path().join("lease-hardlink");
    std::fs::hard_link(temporary.path().join(ROOT_LEASE_NAME), &alias)
        .expect("retained lease hardlink");
    let error = root.identity().expect_err("linked lease must refuse reads");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        error.to_string(),
        "filesystem capability is not an exact single-link regular file"
    );
    assert_eq!(
        std::fs::read(&canary).expect("canary after refusal"),
        b"preserve me"
    );
    std::fs::remove_file(alias).expect("remove disposable hardlink");
    assert_eq!(root.identity().expect("restored lease read"), identity);
    drop(root);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn root_lease_is_a_retained_single_link_file_and_serializes_sessions() {
    use std::os::unix::fs::MetadataExt;

    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let lease = temporary.path().join(ROOT_LEASE_NAME);
    let metadata = std::fs::symlink_metadata(&lease).expect("lease metadata");
    assert!(metadata.file_type().is_file());
    assert_eq!(metadata.nlink(), 1);
    assert!(matches!(
        RootSession::acquire(temporary.path()),
        RootSessionAcquireOutcome::NoEffect(RootSessionError::Busy)
    ));

    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert!(lease.is_file(), "lease file should remain reusable");
    assert!(matches!(
        acquire_test_root(temporary.path()).revoke(),
        RootRevokeOutcome::Revoked
    ));
}

#[cfg(unix)]
#[test]
fn root_lease_rejects_a_noncanonical_portable_alias_before_acquisition() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let alias = temporary.path().join(".AXIAL-ROOT.LEASE");
    std::fs::write(&alias, b"user-owned alias").expect("portable lease alias");

    assert!(matches!(
        RootSession::acquire(temporary.path()),
        RootSessionAcquireOutcome::NoEffect(_)
    ));
    assert!(alias.is_file());
    assert!(
        std::fs::read_dir(temporary.path())
            .expect("list root after lease alias refusal")
            .all(|entry| entry.expect("read root entry").file_name() != ROOT_LEASE_NAME)
    );
}

#[cfg(windows)]
#[test]
fn windows_root_lease_accepts_exact_and_rejects_noncanonical_spelling() {
    let exact = crate::test_tempdir().expect("exact temporary root");
    File::create(exact.path().join(ROOT_LEASE_NAME)).expect("create exact lease");
    assert!(matches!(
        acquire_test_root(exact.path()).revoke(),
        RootRevokeOutcome::Revoked
    ));

    let noncanonical = crate::test_tempdir().expect("noncanonical temporary root");
    let alias = noncanonical.path().join(".AXIAL-ROOT.LEASE");
    std::fs::write(&alias, b"user-owned alias").expect("noncanonical lease alias");
    assert!(matches!(
        RootSession::acquire(noncanonical.path()),
        RootSessionAcquireOutcome::NoEffect(_)
    ));
    let names = std::fs::read_dir(noncanonical.path())
        .expect("enumerate noncanonical root")
        .map(|entry| entry.expect("root entry").file_name())
        .collect::<Vec<_>>();
    assert_eq!(names, [OsString::from(".AXIAL-ROOT.LEASE")]);
}

#[cfg(target_os = "linux")]
#[test]
fn retained_root_lease_rejects_a_new_portable_alias() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let alias = temporary.path().join(".AXIAL-ROOT.LEASE");
    std::fs::write(&alias, b"user-owned alias").expect("portable lease alias");

    assert!(platform::validate_lease(&session.authority.lease).is_err());
    std::fs::remove_file(alias).expect("remove portable lease alias");
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn windows_exclusive_lease_prevents_root_displacement() {
    let temporary = crate::test_tempdir().expect("temporary parent");
    let root = temporary.path().join("app");
    let displaced = temporary.path().join("displaced-app");
    std::fs::create_dir(&root).expect("application root");
    let session = acquire_test_root(&root);

    std::fs::rename(&root, &displaced)
        .expect_err("exclusive lease must prevent live root displacement");
    std::fs::create_dir(&root).expect_err("occupied live root must prevent replacement creation");
    assert!(root.is_dir());
    assert!(!displaced.exists());
    platform::validate_lease(&session.authority.lease).expect("the lease stays bound");
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(windows)]
#[test]
fn windows_exclusive_lease_prevents_binding_substitution() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let lease = temporary.path().join(ROOT_LEASE_NAME);
    let displaced = temporary.path().join("displaced-control");
    std::fs::rename(&lease, &displaced)
        .expect_err("exclusive retained control must prevent displacement");
    std::fs::remove_file(&lease).expect_err("exclusive retained control must prevent removal");
    File::create(&lease).expect_err("exclusive retained control must prevent substitution");

    platform::validate_lease(&session.authority.lease).expect("the lease stays bound");
    assert!(!displaced.exists());
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn root_lease_is_reserved_only_at_the_physical_root() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let nested_path = temporary.path().join("nested");
    std::fs::create_dir(&nested_path).expect("nested directory");
    std::fs::write(nested_path.join(ROOT_LEASE_NAME), b"user-owned").expect("nested user file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let alternate = session
        .admit_absolute_directory(temporary.path())
        .expect("alternate root capability");
    let control = LeafName::new(ROOT_LEASE_NAME).expect("control leaf");
    assert_eq!(
        root.open_file(&control)
            .expect_err("root control must not become a file capability")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        alternate
            .open_file(&control)
            .expect_err("alternate root handle must not bypass control ownership")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let nested = root
        .open_directory(&LeafName::new("nested").expect("nested leaf"))
        .expect("open nested directory");
    nested
        .open_file(&control)
        .expect("same spelling below root remains user-owned");
    drop((nested, alternate, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn root_lease_rejects_links_and_non_files_without_mutating_them() {
    use std::os::unix::fs::symlink;

    for fixture in ["symlink", "hardlink", "directory"] {
        let temporary = crate::test_tempdir().expect("temporary root");
        let lease = temporary.path().join(ROOT_LEASE_NAME);
        match fixture {
            "symlink" => {
                std::fs::write(temporary.path().join("target"), b"target").expect("symlink target");
                symlink("target", &lease).expect("lease symlink");
            }
            "hardlink" => {
                let target = temporary.path().join("target");
                std::fs::write(&target, b"target").expect("hardlink target");
                std::fs::hard_link(target, &lease).expect("lease hardlink");
            }
            "directory" => std::fs::create_dir(&lease).expect("lease directory"),
            _ => unreachable!("closed fixture set"),
        }
        assert!(matches!(
            RootSession::acquire(temporary.path()),
            RootSessionAcquireOutcome::NoEffect(RootSessionError::Lease(_))
        ));
        assert!(std::fs::symlink_metadata(&lease).is_ok());
    }
}

#[test]
fn revoked_capabilities_refuse_operations() {
    let temporary = crate::test_tempdir().expect("temporary root");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(
        root.entries(1)
            .expect_err("revoked capability must refuse")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn named_parks_reject_the_same_native_binding_without_registry_effects() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("World")).expect("test directory");
    std::fs::write(temporary.path().join("State.bin"), b"state").expect("test file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");

    let directory = root
        .open_directory(&LeafName::new("World").expect("directory leaf"))
        .expect("directory capability");
    let directory_error = match directory.park_as(LeafName::new("WORLD").expect("directory alias"))
    {
        DirectoryParkOutcome::NoEffect {
            error,
            item: directory,
        } => {
            drop(directory);
            error
        }
        DirectoryParkOutcome::Applied(_) => panic!("same-binding directory park applied"),
        DirectoryParkOutcome::AppliedUnverified(_) => {
            panic!("same-binding directory park became indeterminate")
        }
    };

    let file = root
        .open_file(&LeafName::new("State.bin").expect("file leaf"))
        .expect("file capability");
    let revision = file.revision().expect("file revision");
    let request = file.park_request(ExpectedFileContent::new(revision, [0_u8; 32]));
    let file_error = match root.park_file_as(
        request,
        LeafName::new("STATE.BIN").expect("file alias"),
        SyncMode::Full,
    ) {
        FileParkOutcome::NoEffect { error, request } => {
            drop(request);
            error
        }
        FileParkOutcome::Parked(_) => panic!("same-binding file park applied"),
        FileParkOutcome::Preserved { .. } => {
            panic!("same-binding file park preserved changed content")
        }
        FileParkOutcome::AppliedUnverified(_) => {
            panic!("same-binding file park became indeterminate")
        }
    };

    let state = session
        .authority
        .operations
        .lock()
        .expect("operation state");
    assert_eq!(state.outstanding_effects, 0);
    assert!(state.file_parks.is_empty());
    assert!(state.directory_parks.is_empty());
    drop(state);
    assert_eq!(directory_error.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(file_error.kind(), io::ErrorKind::InvalidInput);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn preserved_file_acknowledgement_leaves_the_leaf_and_clears_ownership() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::write(temporary.path().join("record.bin"), b"payload").expect("test file");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let parked = park_preservation_test_file(&root);

    parked.validate_current().expect("validate preserved file");
    {
        let state = session
            .authority
            .operations
            .lock()
            .expect("operation state");
        assert_eq!(state.outstanding_effects, 1);
        assert_eq!(state.file_parks.len(), 1);
        assert!(
            state
                .file_parks
                .values()
                .all(|record| record.cleanup.is_some())
        );
    }

    parked
        .acknowledge_preserved()
        .expect("acknowledge preserved file");

    assert!(!temporary.path().join("record.bin").exists());
    assert_eq!(
        std::fs::read(temporary.path().join("record.preserved")).expect("read preserved file"),
        b"payload",
    );
    let state = session
        .authority
        .operations
        .lock()
        .expect("operation state");
    assert_eq!(state.outstanding_effects, 0);
    assert!(state.file_parks.is_empty());
    drop(state);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[test]
fn parent_revision_sampling_preserves_membership_and_revocation() {
    let temporary = crate::test_tempdir().unwrap();
    std::fs::create_dir(temporary.path().join("child")).unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let child = root
        .open_directory(&LeafName::new("child").unwrap())
        .unwrap();
    let reopened = session.root().unwrap();
    assert_eq!(
        root.parent_revisions_to(&root, 0).unwrap(),
        Some(Vec::new())
    );
    assert!(reopened.parent_revisions_to(&child, 1).is_err());
    assert!(child.parent_revisions_to(&root, 1).is_err());
    assert!(
        root.parent_revisions_to(&child, MAX_REVISION_DEPTH + 1)
            .is_err()
    );
    drop(reopened);
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert!(root.parent_revisions_to(&child, 1).is_err());
}

#[test]
fn parent_revision_sampling_retains_admission_until_joined() {
    let temporary = crate::test_tempdir().unwrap();
    std::fs::create_dir(temporary.path().join("child")).unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let descendant = root
        .open_directory(&LeafName::new("child").unwrap())
        .unwrap();
    let (sampled, ready) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::sync_channel(1);
    *root.authority().unwrap().revision_pause.lock().unwrap() = Some(RevisionPause {
        directory: descendant.inner.identity,
        sampled,
        resume,
    });
    let anchor = root.clone();
    let observing = std::thread::spawn(move || anchor.parent_revisions_to(&descendant, 1));
    let reached = ready.recv_timeout(std::time::Duration::from_secs(5));
    let outcome = session.revoke();
    let _ = release.try_send(());
    let observed = observing.join();
    let refusal = match outcome {
        RootRevokeOutcome::Refused(refusal) => refusal,
        other => panic!("live sampling did not retain revocation: {other:?}"),
    };
    let kind = refusal.error().kind();
    drop(root);
    assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
    reached.unwrap();
    assert_eq!(observed.unwrap().unwrap().unwrap().len(), 1);
    assert_eq!(kind, io::ErrorKind::WouldBlock);
}

#[test]
#[cfg(unix)]
fn parent_revision_sampling_refuses_bindings_displaced_after_sampling() {
    for binding in ["parent", "lease", "root"] {
        let temporary = crate::test_tempdir().unwrap();
        let path = temporary.path().join("root");
        std::fs::create_dir_all(path.join("one/two")).unwrap();
        let session = acquire_test_root(&path);
        let root = session.root().unwrap();
        let descendant = root
            .open_directory(&LeafName::new("one").unwrap())
            .unwrap()
            .open_directory(&LeafName::new("two").unwrap())
            .unwrap();
        let (sampled, ready) = std::sync::mpsc::sync_channel(1);
        let (release, resume) = std::sync::mpsc::sync_channel(1);
        *root.authority().unwrap().revision_pause.lock().unwrap() = Some(RevisionPause {
            directory: descendant.inner.identity,
            sampled,
            resume,
        });
        let anchor = root.clone();
        let observing = std::thread::spawn(move || anchor.parent_revisions_to(&descendant, 2));
        let reached = ready.recv_timeout(std::time::Duration::from_secs(5));
        let target = match binding {
            "parent" => path.join("one"),
            "lease" => path.join(ROOT_LEASE_NAME),
            "root" => path.clone(),
            _ => unreachable!(),
        };
        let displaced = temporary.path().join("displaced");
        let mut moved = false;
        let mutation = if reached.is_ok() {
            (|| -> io::Result<()> {
                std::fs::rename(&target, &displaced)?;
                moved = true;
                if binding == "lease" {
                    std::fs::write(&target, b"replacement")
                } else {
                    std::fs::create_dir(&target)
                }
            })()
        } else {
            Err(io::Error::other("sample checkpoint was not reached"))
        };
        let _ = release.try_send(());
        let observed = observing.join();
        if moved {
            if target.exists() {
                if binding == "lease" {
                    std::fs::remove_file(&target).unwrap();
                } else {
                    std::fs::remove_dir(&target).unwrap();
                }
            }
            std::fs::rename(&displaced, &target).unwrap();
        }
        drop(root);
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
        mutation.unwrap();
        assert!(observed.unwrap().is_err(), "accepted displaced {binding}");
    }
}

#[test]
fn parent_revision_sampling_refuses_beyond_its_budget() {
    let temporary = crate::test_tempdir().unwrap();
    std::fs::create_dir_all(temporary.path().join("one/two")).unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let descendant = root
        .open_directory(&LeafName::new("one").unwrap())
        .unwrap()
        .open_directory(&LeafName::new("two").unwrap())
        .unwrap();
    let result = root.parent_revisions_to(&descendant, 1);
    drop((descendant, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert!(result.unwrap().is_none());
}

fn observation_window_fixture(
    temporary: &tempfile::TempDir,
) -> (RootSession, Directory, Directory) {
    std::fs::create_dir_all(temporary.path().join("assets/objects/aa")).unwrap();
    std::fs::create_dir_all(temporary.path().join("other/branch")).unwrap();
    let session = acquire_test_root(temporary.path());
    let root = session.root().unwrap();
    let mut bucket = root.clone();
    for name in ["assets", "objects", "aa"] {
        bucket = bucket
            .open_directory(&LeafName::new(name).unwrap())
            .unwrap();
    }
    (session, root, bucket)
}

#[cfg(unix)]
#[test]
fn observation_window_refuses_ancestry_displaced_after_cached_observation() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let assets = temporary.path().join("assets");
    let mut cached = None;
    let result = root.observe_validated(|| {
        bucket.identity().unwrap();
        std::fs::rename(assets.join("objects"), assets.join("displaced")).unwrap();
        std::fs::create_dir_all(assets.join("objects/aa")).unwrap();
        cached = Some(bucket.identity().is_ok());
    });
    drop((bucket, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(
        cached,
        Some(true),
        "Cached observation awaits closing validation"
    );
    assert!(result.is_err(), "Window returned a displaced observation");
}

#[cfg(unix)]
#[test]
fn nested_observation_windows_validate_each_authority_on_close() {
    let first = crate::test_tempdir().unwrap();
    let second = crate::test_tempdir().unwrap();
    let (first_session, first_root, first_bucket) = observation_window_fixture(&first);
    let (second_session, second_root, second_bucket) = observation_window_fixture(&second);
    let assets = second.path().join("assets");
    let mut cached = None;
    let outer = first_root.observe_validated(|| {
        first_bucket.identity().unwrap();
        second_root.observe_validated(|| {
            second_bucket.identity().unwrap();
            std::fs::rename(assets.join("objects"), assets.join("displaced")).unwrap();
            std::fs::create_dir_all(assets.join("objects/aa")).unwrap();
            cached = Some(second_bucket.identity().is_ok());
        })
    });
    drop((first_bucket, first_root, second_bucket, second_root));
    assert!(matches!(first_session.revoke(), RootRevokeOutcome::Revoked));
    assert!(matches!(
        second_session.revoke(),
        RootRevokeOutcome::Revoked
    ));
    assert_eq!(cached, Some(true), "Nested authority shares its own window");
    assert!(
        outer.unwrap().is_err(),
        "Nested window returned a displaced observation"
    );
}

#[cfg(unix)]
#[test]
fn effect_entry_confirms_cached_observations_before_mutating() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let other = root
        .open_directory(&LeafName::new("other").unwrap())
        .unwrap();
    let assets = temporary.path().join("assets");
    let mut created = None;
    let closed = root.observe_validated(|| {
        bucket.identity().unwrap();
        std::fs::rename(assets.join("objects"), assets.join("displaced")).unwrap();
        std::fs::create_dir_all(assets.join("objects/aa")).unwrap();
        created = Some(other.create_directory(&LeafName::new("created").unwrap()));
    });
    drop((bucket, other, root));
    assert!(closed.is_err());
    assert!(matches!(created, Some(DirectoryCreateOutcome::NoEffect(_))));
    assert!(!temporary.path().join("other/created").exists());
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}

#[cfg(unix)]
#[test]
fn batch_window_reports_ancestry_displaced_after_file_effects() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let assets = temporary.path().join("assets");
    let mut published = None;
    let result = root.batch_validated(|| {
        bucket.identity().unwrap();
        std::fs::rename(assets.join("objects"), assets.join("displaced")).unwrap();
        std::fs::create_dir_all(assets.join("objects/aa")).unwrap();
        let staged = test_sealed_stage(&bucket, b"payload");
        published = Some(matches!(
            staged.promote_no_replace(&bucket, &bucket, &LeafName::new("file").unwrap()),
            FilePromotionOutcome::Applied(_)
        ));
    });
    drop((bucket, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(
        published,
        Some(true),
        "Batched effect awaits closing validation"
    );
    assert!(
        result.is_err(),
        "Batch returned effects in a displaced directory"
    );
    assert!(assets.join("displaced/aa/file").is_file());
}

#[test]
fn observation_window_survives_file_effects_and_directory_rebinding() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let other = root
        .open_directory(&LeafName::new("other").unwrap())
        .unwrap();
    let result = root.observe_validated(|| {
        bucket.identity().unwrap();
        let branch = other
            .open_directory(&LeafName::new("branch").unwrap())
            .unwrap();
        branch.identity().unwrap();
        let staged = test_sealed_stage(&bucket, b"payload");
        let name = LeafName::new("file").unwrap();
        let published = match staged.promote_no_replace(&bucket, &bucket, &name) {
            FilePromotionOutcome::Applied(file) => file,
            _ => panic!("promotion had no exact effect"),
        };
        bucket.identity().unwrap();
        let moved = match branch.move_no_replace(&bucket, &LeafName::new("moved").unwrap()) {
            DirectoryMoveOutcome::Applied(directory) => directory,
            _ => panic!("directory move had no exact effect"),
        };
        moved.identity().unwrap();
        published.revision().unwrap();
    });
    drop((bucket, other, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    result.unwrap();
    assert!(temporary.path().join("assets/objects/aa/moved").is_dir());
}

#[cfg(unix)]
#[test]
fn observation_window_refuses_file_rebound_after_remembered_observation() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let parent = temporary.path().join("assets/objects/aa");
    std::fs::write(parent.join("file"), b"file").unwrap();
    let file = bucket.open_file(&LeafName::new("file").unwrap()).unwrap();
    let mut cached = None;
    let result = root.observe_validated(|| {
        file.revision().unwrap();
        std::fs::rename(parent.join("file"), parent.join("displaced")).unwrap();
        std::fs::write(parent.join("file"), b"other").unwrap();
        cached = Some(file.revision().is_ok());
    });
    drop((file, bucket, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(
        cached,
        Some(true),
        "Remembered binding awaits closing validation"
    );
    assert!(
        result.is_err(),
        "Window returned a rebound file observation"
    );
}

#[test]
fn observation_window_remembers_reopened_file_once() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    std::fs::write(temporary.path().join("assets/objects/aa/file"), b"file").unwrap();
    let name = LeafName::new("file").unwrap();
    let authority = root.authority().unwrap();
    let remembered = root
        .observe_validated(|| {
            for _ in 0..=MAX_OBSERVATION_WINDOW_FILES {
                bucket.open_file(&name).unwrap();
            }
            with_observation_window(&authority, |window| window.files.len())
        })
        .unwrap();
    drop((bucket, root, authority));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(remembered, Some(1));
}

#[test]
fn observation_window_refuses_file_linked_after_remembered_observation() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    let parent = temporary.path().join("assets/objects/aa");
    std::fs::write(parent.join("file"), b"file").unwrap();
    let file = bucket.open_file(&LeafName::new("file").unwrap()).unwrap();
    let mut cached = None;
    let result = root.observe_validated(|| {
        file.revision().unwrap();
        std::fs::hard_link(parent.join("file"), parent.join("alias")).unwrap();
        cached = Some(file.same_file(&file).is_ok());
    });
    let unwindowed = file.same_file(&file);
    drop((file, bucket, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert_eq!(
        cached,
        Some(true),
        "Remembered binding awaits closing validation"
    );
    assert!(
        result.is_err(),
        "Window returned a multiply linked file observation"
    );
    assert!(unwindowed.is_err());
}

#[test]
fn effects_forget_remembered_file_bindings() {
    let temporary = crate::test_tempdir().unwrap();
    let (session, root, bucket) = observation_window_fixture(&temporary);
    std::fs::write(temporary.path().join("assets/objects/aa/file"), b"file").unwrap();
    for batch in [false, true] {
        let name = LeafName::new("file").unwrap();
        let file = bucket.open_file(&name).unwrap();
        let moved = LeafName::new("moved").unwrap();
        let work = || {
            file.revision().unwrap();
            let FileMoveOutcome::Applied(file) = file.move_no_replace(&bucket, &moved) else {
                panic!("file move had no exact effect");
            };
            file.revision().unwrap();
            let FileMoveOutcome::Applied(_) = file.move_no_replace(&bucket, &name) else {
                panic!("file move had no exact effect");
            };
        };
        let result = if batch {
            root.batch_validated(work)
        } else {
            root.observe_validated(work)
        };
        result.unwrap();
    }
    drop((bucket, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    assert!(temporary.path().join("assets/objects/aa/file").is_file());
}

fn paused_file_observation(
    root: &Directory,
    name: &LeafName,
    expected: &FileRevisionObservation,
    windowed: bool,
) -> (
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::SyncSender<()>,
    std::thread::JoinHandle<io::Result<()>>,
) {
    let (opened, ready) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::sync_channel(1);
    *root
        .authority()
        .unwrap()
        .file_observation_pause
        .lock()
        .unwrap() = Some(FileObservationPause {
        parent: root.inner.identity,
        name: name.clone(),
        opened,
        resume,
    });
    let root = root.clone();
    let name = name.clone();
    let expected = expected.clone();
    let observing = std::thread::spawn(move || {
        let observe = || root.validate_file_revision_observation(&name, &expected);
        if windowed {
            root.observe_validated(observe)?
        } else {
            observe()
        }
    });
    (ready, release, observing)
}

fn observation_fixture(
    external: bool,
) -> (
    tempfile::TempDir,
    RootSession,
    Directory,
    std::path::PathBuf,
) {
    let temporary = crate::test_tempdir().unwrap();
    let app = temporary.path().join("app");
    std::fs::create_dir(&app).unwrap();
    let session = acquire_test_root(&app);
    let (directory, path) = if external {
        let library = temporary.path().join("outer/library");
        std::fs::create_dir_all(&library).unwrap();
        (session.admit_absolute_directory(&library).unwrap(), library)
    } else {
        (session.root().unwrap(), app)
    };
    std::fs::write(path.join("sample.bin"), b"sample").unwrap();
    (temporary, session, directory, path)
}

#[cfg(unix)]
#[test]
fn file_revision_observation_refuses_displaced_bindings_after_open() {
    for (external, binding, windowed) in [
        (false, "file"),
        (false, "lease"),
        (false, "root"),
        (true, "file"),
        (true, "lease"),
        (true, "root"),
        (true, "library"),
        (true, "ancestor"),
    ]
    .into_iter()
    .flat_map(|(external, binding)| [false, true].map(|windowed| (external, binding, windowed)))
    {
        let (temporary, session, root, root_path) = observation_fixture(external);
        let name = LeafName::new("sample.bin").unwrap();
        let file = root.open_file(&name).unwrap();
        let expected = file.revision().unwrap().observation();
        let (ready, release, observing) =
            paused_file_observation(&root, &name, &expected, windowed);
        let opened = ready.recv_timeout(std::time::Duration::from_secs(5));
        let path = match binding {
            "file" => root_path.join("sample.bin"),
            "lease" => temporary.path().join("app").join(ROOT_LEASE_NAME),
            "root" => temporary.path().join("app"),
            "library" => root_path.clone(),
            "ancestor" => root_path.parent().unwrap().to_path_buf(),
            _ => unreachable!(),
        };
        let displaced = temporary.path().join("displaced");
        let directory_binding = path.is_dir();
        let mut moved = false;
        let mutation = if opened.is_ok() {
            (|| -> io::Result<()> {
                std::fs::rename(&path, &displaced)?;
                moved = true;
                if directory_binding {
                    std::fs::create_dir(&path)
                } else {
                    std::fs::write(&path, b"sample")
                }
            })()
        } else {
            Err(io::Error::other("observation did not reach native open"))
        };
        let _ = release.try_send(());
        let observed = observing.join();
        if moved {
            if path.exists() {
                if directory_binding {
                    std::fs::remove_dir(&path).unwrap();
                } else {
                    std::fs::remove_file(&path).unwrap();
                }
            }
            std::fs::rename(&displaced, &path).unwrap();
        }
        let preserved = std::fs::read(root_path.join("sample.bin"));
        drop((file, expected, root));
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
        mutation.unwrap();
        assert!(observed.unwrap().is_err(), "accepted displaced {binding}");
        assert_eq!(preserved.unwrap(), b"sample");
    }
}

#[test]
fn file_revision_observation_refuses_original_proof_after_file_changes() {
    for (external, change) in [false, true].into_iter().flat_map(|external| {
        [
            "replacement",
            "missing",
            "hardlink",
            "directory",
            "restored bytes",
        ]
        .map(|change| (external, change))
    }) {
        let (temporary, session, root, root_path) = observation_fixture(external);
        let path = root_path.join("sample.bin");
        let name = LeafName::new("sample.bin").unwrap();
        let file = root.open_file(&name).unwrap();
        let expected = file.revision().unwrap().observation();
        match change {
            "replacement" => {
                std::fs::rename(&path, temporary.path().join("previous")).unwrap();
                std::fs::write(&path, b"sample").unwrap();
            }
            "missing" => std::fs::remove_file(&path).unwrap(),
            "hardlink" => std::fs::hard_link(&path, temporary.path().join("alias")).unwrap(),
            "directory" => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            "restored bytes" => {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    std::fs::write(&path, b"change").unwrap();
                    if file.revision().unwrap().observation() != expected {
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "file stamp did not change"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                std::fs::write(&path, b"sample").unwrap();
                assert!(file.revision().unwrap().observation() != expected);
            }
            _ => unreachable!(),
        }
        let observed = root.validate_file_revision_observation(&name, &expected);
        drop((file, expected, root));
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
        assert!(observed.is_err(), "accepted original proof after {change}");
    }
}

#[test]
fn file_revision_observation_holds_admission_until_joined() {
    for external in [false, true] {
        let (_temporary, session, root, root_path) = observation_fixture(external);
        let name = LeafName::new("sample.bin").unwrap();
        let expected = root
            .open_file(&name)
            .unwrap()
            .revision()
            .unwrap()
            .observation();
        let (ready, release, observing) = paused_file_observation(&root, &name, &expected, false);
        let opened = ready.recv_timeout(std::time::Duration::from_secs(5));
        let outcome = session.revoke();
        let _ = release.try_send(());
        let observed = observing.join();
        let refusal = match outcome {
            RootRevokeOutcome::Refused(refusal) => refusal,
            other => panic!("live observation did not retain revocation: {other:?}"),
        };
        let kind = refusal.error().kind();
        let retired = root.clone();
        drop(root);
        assert!(matches!(refusal.retry(), RootRevokeOutcome::Revoked));
        opened.unwrap();
        observed.unwrap().unwrap();
        assert_eq!(kind, io::ErrorKind::WouldBlock);
        assert!(
            retired
                .validate_file_revision_observation(&name, &expected)
                .is_err()
        );
        assert_eq!(
            std::fs::read(root_path.join("sample.bin")).unwrap(),
            b"sample"
        );
    }
}

#[test]
fn stable_headers_reserve_checked_out_creates_and_directory_parks() {
    let temporary = crate::test_tempdir().expect("temporary root");
    std::fs::create_dir(temporary.path().join("folder")).expect("parked directory");
    let session = acquire_test_root(temporary.path());
    let root = session.root().expect("root capability");
    let authority = root.authority().expect("root authority");
    let operation = authority.enter().expect("create reservation operation");

    let stage_name = LeafName::new("stage-create").expect("stage create leaf");
    let mut stage_create = authority
        .reserve_stage_create(&operation, &root, &stage_name)
        .expect("stage create reservation");
    let stage_guard = authority
        .take_stage_create(&operation, &stage_create)
        .expect("checked-out stage create");
    let stage_conflict = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: stage_name,
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("stage-conflict-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect_err("checked-out stage create must retain its leaf");
    assert_eq!(stage_conflict.kind(), io::ErrorKind::WouldBlock);
    let mut unrelated = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("stage-unrelated-source").expect("source"),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("stage-unrelated-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect("checked-out stage create must not block a sibling");
    unrelated.settle(&operation).expect("settle sibling move");
    stage_guard.disarm(&mut stage_create, &operation);

    let directory_name = LeafName::new("directory-create").expect("directory create leaf");
    let mut directory_create = authority
        .reserve_directory_create(&operation, &root, &directory_name)
        .expect("directory create reservation")
        .0;
    let directory_guard = authority
        .take_directory_create(&operation, &directory_create)
        .expect("checked-out directory create");
    let directory_conflict = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: directory_name,
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("directory-conflict-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect_err("checked-out directory create must retain its leaf");
    assert_eq!(directory_conflict.kind(), io::ErrorKind::WouldBlock);
    let mut unrelated = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("directory-unrelated-source").expect("source"),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("directory-unrelated-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect("identity-unknown directory create must permit an unrelated sibling");
    unrelated.settle(&operation).expect("settle sibling move");
    directory_guard.disarm(&mut directory_create, &operation);
    let mut unrelated = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("directory-unrelated-source").expect("source"),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("directory-unrelated-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect("settled directory create releases unrelated siblings");
    unrelated.settle(&operation).expect("settle sibling move");
    drop(operation);

    let parked = park_test_directory(&root, "folder", "folder.park");
    let operation = authority
        .enter_directory_park(&parked.token)
        .expect("directory park operation");
    let guard = authority
        .take_directory_park(&operation, &parked.token)
        .expect("checked-out directory park");
    let park_conflict = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("folder").expect("original leaf"),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("park-conflict-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect_err("checked-out directory park must retain its original leaf");
    assert_eq!(park_conflict.kind(), io::ErrorKind::WouldBlock);
    let mut unrelated = MoveEffectToken::reserve(
        &authority,
        &operation,
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("park-unrelated-source").expect("source"),
        },
        NamespaceLeaf {
            parent: root.clone(),
            name: LeafName::new("park-unrelated-destination").expect("destination"),
        },
        None,
        None,
    )
    .expect("checked-out directory park must not block a sibling");
    unrelated.settle(&operation).expect("settle sibling move");
    drop(guard);
    drop(operation);
    let restored = match parked.restore() {
        DirectoryRestoreOutcome::Applied(directory) => directory,
        DirectoryRestoreOutcome::NoEffect { error, .. } => {
            panic!("directory restoration had no effect: {error}")
        }
        DirectoryRestoreOutcome::AppliedUnverified(obligation) => {
            panic!(
                "directory restoration was indeterminate: {}",
                obligation.error()
            )
        }
    };

    drop((restored, authority, root));
    assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
}
