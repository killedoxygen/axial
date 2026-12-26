//! Removes an instance. The folder leaves its place in one move, so a program
//! that has something open in it stops the removal before anything has changed.
//! Then the record goes, and the files after it. After an exit a folder whose
//! record is still there comes back; the others are on their way out.

use super::{
    create::{INITIAL_DIRECTORIES, InstanceService},
    directory::{CREATED_REVISION, RegisteredInstance, bring_back, instances_folder},
    model::{InstanceError, InstanceId, InstanceRecord, InstanceResult},
};
use crate::{library::GenerationPin, tasks::TaskHandle};
use axial_fs::{EntryKind, REMOVED, flush, list, move_new, remove_tree};
use std::{io, path::Path};

impl InstanceService {
    pub fn delete(
        &self,
        id: &InstanceId,
        keep_files: bool,
    ) -> InstanceResult<TaskHandle<InstanceResult<()>>> {
        let (pin, lease) = self.reserve(id)?;
        if crate::content::install::has_pending(self.registry().storage(), id)? {
            return Err(InstanceError::Busy);
        }
        let record = self.registry().get_live(id)?;
        let service = self.clone();
        self.tasks
            .try_spawn_blocking((pin.clone(), lease), move |cancel| {
                bring_back(&instances_folder(&pin)?, &record.instance.id)?;
                if cancel.is_cancelled() {
                    Err(InstanceError::Cancelled)
                } else if keep_files {
                    service.forget(&record)
                } else {
                    service.remove(&record, &pin, |_| Ok(())).map(|_| ())
                }
            })
            .map_err(|_| InstanceError::Closed)
    }

    /// Removes an instance that is as its setup made it, and says whether it was.
    pub(crate) fn delete_untouched(
        &self,
        admitted: RegisteredInstance,
    ) -> InstanceResult<TaskHandle<InstanceResult<bool>>> {
        let guards = (admitted.generation().clone(), admitted.lease().clone());
        let pin = guards.0.clone();
        let record = admitted.record().clone();
        drop(admitted);
        let service = self.clone();
        self.tasks
            .try_spawn_blocking(guards, move |_| {
                let id = &record.instance.id;
                // Its creation is the only change of the record so far.
                if record.revision != CREATED_REVISION
                    || !super::setup::has_pending(service.registry().storage(), id)?
                    || crate::content::install::has_pending(service.registry().storage(), id)?
                {
                    return Ok(false);
                }
                match service.remove(&record, &pin, untouched) {
                    Err(InstanceError::Conflict) => Ok(false),
                    removed => removed.map(|()| true),
                }
            })
            .map_err(|_| InstanceError::Closed)
    }

    fn remove(
        &self,
        record: &InstanceRecord,
        pin: &GenerationPin,
        check: impl FnOnce(&Path) -> InstanceResult<()>,
    ) -> InstanceResult<()> {
        let instances = instances_folder(pin)?;
        let id = &record.instance.id;
        let game = instances.join(id.as_str());
        let leaving = instances.join(format!("{REMOVED}{id}"));
        match move_new(&game, &leaving) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return self.forget(record),
            moved => moved?,
        }
        let forgotten = check(&leaving)
            .and_then(|()| Ok(flush(&instances)?))
            .and_then(|()| self.forget(record));
        if forgotten.is_err() {
            // The next start does it, if a program holds something open now.
            let _ = move_new(&leaving, &game);
            return forgotten;
        }
        // A power cut must not bring back the record without its files.
        let ended = flush(&instances).and_then(|()| remove_tree(&leaving));
        if let Err(error) = ended {
            tracing::warn!(kind = ?error.kind(), "the files of a removed instance go with the next start");
        }
        Ok(())
    }

    fn forget(&self, record: &InstanceRecord) -> InstanceResult<()> {
        self.registry().storage().transaction(|tx| {
            self.registry().remove(tx, record)?;
            tx.execute(
                "DELETE FROM instance_setups WHERE instance_id=?1 AND phase='pending'",
                [record.instance.id.as_str()],
            )?;
            Ok(())
        })
    }
}

/// Whether nothing is in the folder that its creation did not put there.
fn untouched(game: &Path) -> InstanceResult<()> {
    let mut folders = 0;
    for (name, kind) in list(game)? {
        let known = match kind {
            EntryKind::Directory => {
                folders += 1;
                INITIAL_DIRECTORIES.iter().any(|folder| name == *folder)
                    && list(&game.join(&name))?.is_empty()
            }
            EntryKind::File => name == super::from_pack::STORED_ARCHIVE,
            _ => false,
        };
        if !known {
            return Err(InstanceError::Conflict);
        }
    }
    (folders == INITIAL_DIRECTORIES.len())
        .then_some(())
        .ok_or(InstanceError::Conflict)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::{
        create::{SetupIntent, tests as creation},
        model::InstancePatch,
        setup::has_pending,
    };
    use std::fs;

    async fn queued_setup(service: &InstanceService) -> RegisteredInstance {
        let work = service.create_admitted(
            creation::request("Queued setup"),
            creation::target(),
            service.directories().library().admit().unwrap(),
            SetupIntent {
                plan_id: uuid::Uuid::new_v4().to_string(),
                request_json: "{}".into(),
                archive: Some(b"archive".as_slice().into()),
            },
        );
        work.unwrap().join().await.unwrap().unwrap()
    }

    async fn deleted(
        service: &InstanceService,
        id: &InstanceId,
        keep_files: bool,
    ) -> InstanceResult<()> {
        service.delete(id, keep_files)?.join().await.unwrap()
    }

    #[tokio::test]
    async fn an_instance_goes_with_its_files_or_without_them() {
        let (root, service) = creation::fixture();
        let kept = creation::create(&service, "Keep").await.id;
        let gone = creation::create(&service, "Delete").await.id;
        let elsewhere = root.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("world"), b"linked").unwrap();
        let folder = |id| creation::payload_path(&service, id);
        for id in [&kept, &gone] {
            fs::write(folder(id).join("options.txt"), b"settings").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&elsewhere, folder(id).join("saves/Linked")).unwrap();
        }
        let playing = service.directories.admit(&gone).unwrap();
        assert!(matches!(
            deleted(&service, &gone, false).await,
            Err(InstanceError::Busy)
        ));
        drop(playing);
        deleted(&service, &kept, true).await.unwrap();
        deleted(&service, &gone, false).await.unwrap();
        assert_eq!(
            fs::read(folder(&kept).join("options.txt")).unwrap(),
            b"settings"
        );
        assert!(!folder(&gone).exists());
        assert_eq!(fs::read(elsewhere.join("world")).unwrap(), b"linked");
        assert!(service.registry().list().unwrap().is_empty());
        let left = list(&root.path().join("instances")).unwrap();
        assert_eq!(left.len(), 1);
    }

    #[tokio::test]
    async fn an_instance_without_its_folder_goes_too() {
        let (_root, service) = creation::fixture();
        let id = creation::create(&service, "Moved away").await.id;
        fs::remove_dir_all(creation::payload_path(&service, &id)).unwrap();
        deleted(&service, &id, false).await.unwrap();
        assert!(service.registry().list().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_removal_that_fails_changes_nothing() {
        for keep_files in [None, Some(true), Some(false)] {
            let (root, service) = creation::fixture();
            let admitted = queued_setup(&service).await;
            let id = admitted.record().instance.id.clone();
            service.registry().select(&id).unwrap();
            let refuse = "CREATE TRIGGER refuse BEFORE DELETE ON instance_setups
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;";
            let storage = service.registry().storage();
            storage.execute(refuse, []).unwrap();
            let result = match keep_files {
                None => {
                    let work = service.delete_untouched(admitted).unwrap();
                    work.join().await.unwrap().map(|_| ())
                }
                Some(keep_files) => {
                    drop(admitted);
                    deleted(&service, &id, keep_files).await
                }
            };
            assert!(matches!(result, Err(InstanceError::Storage(_))));
            assert!(creation::payload_path(&service, &id).join("mods").is_dir());
            assert_eq!(list(&root.path().join("instances")).unwrap().len(), 1);
            assert!(service.registry().get_live(&id).is_ok());
            assert_eq!(
                service.registry().last_instance_id().unwrap(),
                Some(id.clone())
            );
            assert!(has_pending(storage, &id).unwrap());
        }
    }

    #[tokio::test]
    async fn an_unfinished_change_of_the_content_comes_first() {
        let (_root, service) = creation::fixture();
        let id = queued_setup(&service).await.record().instance.id.clone();
        let change = "INSERT INTO content_batches VALUES(?1,'unfinished')";
        let storage = service.registry().storage();
        storage.execute(change, [id.as_str()]).unwrap();
        for keep_files in [true, false] {
            let refused = deleted(&service, &id, keep_files).await;
            assert!(matches!(refused, Err(InstanceError::Busy)));
        }
        assert!(service.registry().get_live(&id).is_ok());
        assert!(has_pending(storage, &id).unwrap());
    }

    #[tokio::test]
    async fn a_setup_takes_its_instance_along_only_while_nothing_is_in_it() {
        for change in ["none", "file", "world", "folder", "missing", "name"] {
            let (_root, service) = creation::fixture();
            let mut admitted = queued_setup(&service).await;
            let id = admitted.record().instance.id.clone();
            let game = creation::payload_path(&service, &id);
            match change {
                "file" => fs::write(game.join("options.txt"), b"settings").unwrap(),
                "world" => fs::create_dir(game.join("saves/World")).unwrap(),
                "folder" => fs::create_dir(game.join("custom")).unwrap(),
                "missing" => fs::remove_dir(game.join("mods")).unwrap(),
                "name" => {
                    let patch = InstancePatch {
                        name: Some("Mine".into()),
                        ..Default::default()
                    };
                    let record = service.registry().update(&id, patch).unwrap();
                    admitted = crate::instances::directory::InstanceDirectories::admit_record(
                        service.registry().clone(),
                        record,
                        admitted.generation().clone(),
                        admitted.lease().clone(),
                    )
                    .unwrap();
                }
                _ => {}
            }
            let before = list(&game).unwrap().len();
            let work = service.delete_untouched(admitted).unwrap();
            let removed = work.join().await.unwrap().unwrap();
            assert_eq!(removed, change == "none", "{change}");
            assert_eq!(service.registry().get_live(&id).is_err(), removed);
            assert_eq!(game.exists(), !removed);
            if !removed {
                assert_eq!(list(&game).unwrap().len(), before);
                assert!(has_pending(service.registry().storage(), &id).unwrap());
                deleted(&service, &id, false).await.unwrap();
                assert!(!game.exists());
            }
        }
    }
}
