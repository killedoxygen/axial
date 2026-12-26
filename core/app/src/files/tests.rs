use super::*;
use crate::library::LibraryLifecycle;

fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
}

fn fixture(path: &std::path::Path) -> LibraryLifecycle {
    LibraryLifecycle::open(path).unwrap()
}

#[test]
fn scoped_projection_follows_exact_directory_identity() {
    let temp = temporary();
    std::fs::create_dir(temp.path().join("instance")).unwrap();
    let owner = fixture(temp.path());
    let root = owner.admit().unwrap().files().unwrap();
    let child = root
        .open_directory(&PortableName::new_exact("instance").unwrap())
        .unwrap();
    assert_eq!(
        child.read_projection().unwrap(),
        temp.path().join("instance")
    );
    std::fs::rename(temp.path().join("instance"), temp.path().join("original")).unwrap();
    std::fs::create_dir(temp.path().join("instance")).unwrap();
    assert!(child.read_projection().is_err());
    drop((child, root));
}

#[test]
fn empty_stage_payload_still_claims_its_only_writer() {
    let temp = temporary();
    let owner = fixture(temp.path());
    let root = owner.admit().unwrap().files().unwrap();
    let mut stage = match root.stage_in_build(&PortableName::new_exact("payload").unwrap()) {
        StageCreateOutcome::Created(stage) => stage,
        outcome => panic!("unexpected create: {outcome:?}"),
    };
    stage.write_all(b"").unwrap();
    assert!(stage.write_all(b"replacement").is_err());
    let (outcome, pin) = stage.discard().into_parts();
    assert!(matches!(outcome, axial_fs::StageDiscardOutcome::Discarded));
    drop((pin, root));
}

#[test]
fn unrelated_directory_cannot_be_paired_with_a_library_pin() {
    let first = temporary();
    let second = temporary();
    let first_owner = fixture(first.path());
    let second_owner = fixture(second.path());
    let first_pin = first_owner.admit().unwrap();
    let second_pin = second_owner.admit().unwrap();
    let directory = first_pin.directory().unwrap();
    assert!(ScopedDirectory::from_admitted(directory, second_pin).is_err());
    drop(first_pin);
}
