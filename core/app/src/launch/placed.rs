//! Old versions read files from the folder of their instance: their sounds, and the libraries of
//! Forge. What is missing there is copied before Play. What is there stays as it is, because
//! players change these files.

use super::coordinator::{LaunchError, install_read_error};
use crate::install::artifacts::{GameFolderFile, InstalledVersionReceipt};
use crate::tasks::CancellationToken;
use std::fs::{self, File};
use std::io;
use std::path::Path;

/// Holds the copies until all of them are whole.
const PARTS: &str = ".axial-files";

pub(super) async fn place(
    installed: &InstalledVersionReceipt,
    game: &Path,
    cancellation: &CancellationToken,
) -> Result<(), LaunchError> {
    let (installed, game) = (installed.clone(), game.to_owned());
    let cancellation = cancellation.clone();
    let work = move || {
        let files = installed.game_folder_files().map_err(install_read_error)?;
        copy_missing(&game, files, || cancellation.is_cancelled()).map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                return LaunchError::Cancelled;
            }
            tracing::warn!(kind = ?error.kind(), "The files of an old version could not be copied");
            LaunchError::PreparationFailed
        })
    };
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|_| LaunchError::PreparationFailed)?
}

fn copy_missing(
    game: &Path,
    mut files: Vec<GameFolderFile>,
    is_cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    files.retain(|file| fs::symlink_metadata(game.join(&file.to)).is_err());
    if files.is_empty() {
        return Ok(());
    }
    let parts = game.join(PARTS);
    axial_fs::remove_tree(&parts)?;
    fs::create_dir(&parts)?;
    let copied = (|| {
        let part = |index: usize| parts.join(index.to_string());
        for (index, file) in files.iter().enumerate() {
            if is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            fs::copy(&file.from, part(index))?;
            axial_fs::hand_over(&File::options().write(true).open(part(index))?)?;
        }
        // A file that has its name is never looked at again.
        axial_fs::flush(game)?;
        for (index, file) in files.iter().enumerate() {
            let to = axial_fs::inside(game, &file.to)?;
            fs::create_dir_all(to.parent().unwrap_or(game))?;
            axial_fs::move_new(&part(index), &to)?;
        }
        Ok(())
    })();
    let _ = axial_fs::remove_tree(&parts);
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_files_are_copied_and_what_the_player_changed_stays() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("game");
        fs::create_dir_all(game.join("resources/sound")).unwrap();
        fs::create_dir(game.join(PARTS)).unwrap();
        fs::write(game.join(PARTS).join("0"), b"half").unwrap();
        fs::write(game.join("resources/sound/mine.ogg"), b"mine").unwrap();
        fs::write(folder.path().join("object"), b"sound").unwrap();
        let place = |names: &[&str], is_cancelled| {
            let files = names.iter().map(|name| GameFolderFile {
                from: folder.path().join("object"),
                to: format!("resources/sound/{name}"),
            });
            copy_missing(&game, files.collect(), || is_cancelled)
        };
        let read = |name: &str| fs::read(game.join("resources/sound").join(name));

        let cancelled = place(&["mine.ogg", "new/step.ogg"], true).unwrap_err();
        assert_eq!(cancelled.kind(), io::ErrorKind::Interrupted);
        assert!(read("new/step.ogg").is_err());

        place(&["mine.ogg", "new/step.ogg"], false).unwrap();
        assert_eq!(read("mine.ogg").unwrap(), b"mine");
        assert_eq!(read("new/step.ogg").unwrap(), b"sound");
        assert!(!game.join(PARTS).exists());
    }
}
