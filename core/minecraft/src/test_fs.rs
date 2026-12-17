use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn test_temp_root() -> PathBuf {
    fs::canonicalize(std::env::temp_dir()).expect("canonical temporary test parent")
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SnapshotEntry {
    Directory,
    Lease(u64),
    File(Vec<u8>),
    Link(PathBuf),
}

pub(crate) fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, SnapshotEntry> {
    fn visit(root: &Path, path: &Path, snapshot: &mut BTreeMap<PathBuf, SnapshotEntry>) {
        for entry in fs::read_dir(path).expect("snapshot directory") {
            let path = entry.expect("snapshot entry").path();
            let metadata = fs::symlink_metadata(&path).expect("snapshot metadata");
            let relative = path.strip_prefix(root).unwrap();
            let item = if cfg!(windows) && relative == Path::new(axial_fs::ROOT_LEASE_NAME) {
                assert!(metadata.is_file());
                SnapshotEntry::Lease(metadata.len())
            } else if metadata.is_dir() {
                visit(root, &path, snapshot);
                SnapshotEntry::Directory
            } else if metadata.file_type().is_symlink() {
                SnapshotEntry::Link(fs::read_link(&path).expect("snapshot link"))
            } else {
                SnapshotEntry::File(fs::read(&path).expect("snapshot file"))
            };
            snapshot.insert(relative.to_owned(), item);
        }
    }

    let mut snapshot = BTreeMap::new();
    if root.try_exists().unwrap() {
        visit(root, root, &mut snapshot);
    }
    snapshot
}
