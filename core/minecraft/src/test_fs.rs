use std::{fs, path::PathBuf};

pub(crate) fn test_temp_root() -> PathBuf {
    fs::canonicalize(std::env::temp_dir()).expect("canonical temporary test parent")
}
