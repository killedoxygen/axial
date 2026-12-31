//! Updates come from the page, so a version whose page doesn't come up could never
//! be replaced by a better one. Axial therefore counts the starts since its page
//! last worked, and looks for a newer version before it tries once more.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Holds one byte for each start.
const FILE: &str = ".axial-unopened";
/// A single one can be a window that was closed at once, or a power cut.
const ENOUGH: usize = 2;

#[derive(Clone)]
pub struct Starts {
    file: PathBuf,
    before: usize,
}

impl Starts {
    /// Counts this start. A profile that doesn't exist yet has none before it.
    pub fn count(profile: &Path) -> Self {
        let file = profile.join(FILE);
        let before = fs::metadata(&file).map_or(0, |file| file.len() as usize);
        let starts = Self { file, before };
        starts.save(before + 1);
        starts
    }

    /// Whether Axial has to be repaired first. The count starts over with that,
    /// so a repair that goes wrong never keeps Axial from being opened.
    pub fn need_repair(&self) -> bool {
        let need = self.before >= ENOUGH;
        if need {
            self.opened();
        }
        need
    }

    /// The page works: it asks for updates itself.
    pub fn opened(&self) {
        let _ = fs::remove_file(&self.file);
    }

    /// This start only showed the window of the Axial that was open.
    pub fn take_back(&self) {
        self.save(self.before);
    }

    fn save(&self, count: usize) {
        let _ = fs::write(&self.file, vec![b'.'; count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_starts_in_a_row_without_a_page_ask_for_a_repair() {
        let profile = tempfile::tempdir().unwrap();
        let start = || Starts::count(profile.path());
        assert!(!start().need_repair());
        start().opened();
        assert!(!start().need_repair());
        start().take_back();
        assert!(!start().need_repair());
        assert!(start().need_repair());
        // Then Axial is tried again before the next repair.
        assert!(!start().need_repair());

        let missing = profile.path().join("missing");
        for _ in 0..4 {
            assert!(!Starts::count(&missing).need_repair());
        }
        assert!(!missing.exists());
    }
}
