//! Where the folders of an instance are, for the player's own file manager.

use crate::{
    files::{PortableName, ScopedDirectory},
    instances::{
        create::InstanceService,
        model::{InstanceError, InstanceId},
    },
};
use axial_fs::FileTrouble;
use std::{io, path::PathBuf};

const SUBFOLDERS: [&str; 8] = [
    "mods",
    "saves",
    "resourcepacks",
    "shaderpacks",
    "config",
    "screenshots",
    "logs",
    "backups",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FolderError {
    #[error("This folder can't be opened from here.")]
    InvalidFolder,
    #[error("The instance was not found.")]
    NotFound,
    #[error("The instance is in use. Wait for the game or the current change to finish.")]
    Busy,
    #[error(transparent)]
    Prepare(FileTrouble),
    #[error("Could not open the instance folder. Check desktop permissions and try again.")]
    Spawn,
    #[error("An earlier change to this instance isn't finished. Restart Axial to finish it.")]
    Pending,
}

/// The folder that all instances share.
pub fn library(instances: &InstanceService) -> Result<PathBuf, FolderError> {
    path(&instances.directories().parent().map_err(instance_error)?)
}

/// What a removal left of an instance.
fn kept(instances: &InstanceService, id: &InstanceId) -> Result<PathBuf, FolderError> {
    let name = PortableName::new_exact(id.as_str()).map_err(|_| FolderError::NotFound)?;
    let parent = instances.directories().parent().map_err(instance_error)?;
    path(
        &parent
            .open_directory(&name)
            .map_err(|_| FolderError::NotFound)?,
    )
}

/// The game folder or one inside it. The game makes some of them only when it
/// needs them, so a missing one is made here.
pub fn folder(
    instances: &InstanceService,
    id: &InstanceId,
    sub: Option<&str>,
) -> Result<PathBuf, FolderError> {
    let instance = match instances.directories().admit_read(id) {
        Err(InstanceError::NotFound) if sub.is_none() => return kept(instances, id),
        instance => instance.map_err(instance_error)?,
    };
    let game = instance.game_directory();
    let Some(sub) = sub else {
        return path(game);
    };
    if !SUBFOLDERS.contains(&sub) {
        return Err(FolderError::InvalidFolder);
    }
    let name = PortableName::new_exact(sub).expect("fixed portable folder");
    match game.open_directory(&name) {
        Ok(folder) => path(&folder),
        Err(error) if error.kind() == io::ErrorKind::NotFound => path(&make(instances, id, &name)?),
        Err(error) => Err(FolderError::Prepare(error.into())),
    }
}

fn path(folder: &ScopedDirectory) -> Result<PathBuf, FolderError> {
    folder
        .read_projection()
        .map_err(|error| FolderError::Prepare(error.into()))
}

fn make(
    instances: &InstanceService,
    id: &InstanceId,
    name: &PortableName,
) -> Result<ScopedDirectory, FolderError> {
    let instance = instances.directories().admit(id).map_err(instance_error)?;
    instances
        .for_operation(id.clone())
        .fresh_directory(instance.game_directory(), name)
        .map_err(|error| {
            if matches!(error, InstanceError::SettlementRequired) {
                instances.hold_admission(
                    id.clone(),
                    instance.generation().clone(),
                    instance.exclusion().clone(),
                );
            }
            instance_error(error)
        })
}

fn instance_error(error: InstanceError) -> FolderError {
    match error {
        InstanceError::NotFound => FolderError::NotFound,
        InstanceError::Busy | InstanceError::LibraryUnavailable => FolderError::Busy,
        InstanceError::SettlementRequired => FolderError::Pending,
        InstanceError::Files(trouble) => FolderError::Prepare(trouble),
        _ => FolderError::Prepare(FileTrouble::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::{
        create::tests::{create, fixture},
        delete::DeleteIntent,
    };

    async fn created() -> (tempfile::TempDir, InstanceService, InstanceId, PathBuf) {
        let (root, instances) = fixture();
        let id = create(&instances, "Folder fixture").await.id;
        let game = folder(&instances, &id, None).unwrap();
        (root, instances, id, game)
    }

    #[tokio::test]
    async fn a_missing_folder_is_made_and_a_running_game_only_keeps_that() {
        let (_root, instances, id, game) = created().await;
        for sub in SUBFOLDERS {
            let _ = std::fs::remove_dir(game.join(sub));
            for _ in 0..2 {
                assert_eq!(folder(&instances, &id, Some(sub)), Ok(game.join(sub)));
                assert!(game.join(sub).is_dir());
            }
        }
        std::fs::remove_dir(game.join("logs")).unwrap();
        let playing = instances.directories().admit(&id).unwrap();
        assert_eq!(folder(&instances, &id, None), Ok(game.clone()));
        assert!(folder(&instances, &id, Some("mods")).is_ok());
        assert_eq!(
            folder(&instances, &id, Some("logs")),
            Err(FolderError::Busy)
        );
        drop(playing);
        assert!(folder(&instances, &id, Some("logs")).is_ok());
    }

    #[tokio::test]
    async fn kept_files_can_be_opened_after_the_removal() {
        let (_root, instances, id, game) = created().await;
        let removal = instances.delete(&id, DeleteIntent::KeepFiles, uuid::Uuid::new_v4());
        removal.unwrap().join().await.unwrap().unwrap();
        assert_eq!(folder(&instances, &id, None), Ok(game.clone()));
        let refused = folder(&instances, &id, Some("mods"));
        assert_eq!(refused, Err(FolderError::NotFound));
        assert_eq!(library(&instances), Ok(game.parent().unwrap().to_owned()));
    }

    #[tokio::test]
    async fn nothing_outside_the_instance_is_shown() {
        let (root, instances, id, game) = created().await;
        let missing = folder(&instances, &InstanceId::new(), None);
        assert_eq!(missing, Err(FolderError::NotFound));
        for sub in [
            "",
            "..",
            "../outside",
            "/tmp",
            "mods/",
            "Mods",
            "C:\\Windows",
        ] {
            let refused = folder(&instances, &id, Some(sub));
            assert_eq!(refused, Err(FolderError::InvalidFolder), "{sub:?}");
        }
        assert!(!root.path().join("outside").exists());
        let _ = std::fs::remove_dir(game.join("logs"));
        std::fs::write(game.join("logs"), b"not a folder").unwrap();
        let refused = folder(&instances, &id, Some("logs"));
        assert!(matches!(refused, Err(FolderError::Prepare(_))));
        #[cfg(unix)]
        {
            std::fs::remove_file(game.join("logs")).unwrap();
            std::os::unix::fs::symlink(root.path(), game.join("logs")).unwrap();
            let refused = folder(&instances, &id, Some("logs"));
            assert!(matches!(refused, Err(FolderError::Prepare(_))));
        }
    }
}
