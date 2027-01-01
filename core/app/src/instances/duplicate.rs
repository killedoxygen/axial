//! Duplicates an instance. The copy shows up once all its files are there, and
//! the original stays as it is.

use std::path::Path;

use super::{
    copy::{Copier, Everything, made_again, unfinished},
    create::{Contents, InstanceService, public_instance},
    model::{Instance, InstanceError, InstanceId, InstanceResult},
};
use crate::tasks::{CancellationToken, TaskHandle};

impl InstanceService {
    pub fn duplicate(
        &self,
        id: &InstanceId,
    ) -> InstanceResult<TaskHandle<InstanceResult<Instance>>> {
        let source = self.directories.admit(id)?;
        let pin = source.generation().clone();
        let mut instance = source.record().instance.clone();
        instance.id = InstanceId::new();
        instance.tone = None;
        instance.name.push_str(" copy");
        let lease = self.lease(&instance.id)?;
        let service = self.clone();
        self.tasks
            .try_spawn_blocking((pin.clone(), lease, source.clone()), move |cancel| {
                let contents = Contents::Duplicate(source);
                let record = service.publish(instance, &pin, contents, None, &cancel)?;
                Ok(public_instance(record.instance))
            })
            .map_err(|_| InstanceError::Closed)
    }
}

/// Everything comes along that the game does not make again.
pub(super) fn copy_game(
    source: &Path,
    target: &Path,
    cancel: &CancellationToken,
) -> InstanceResult<()> {
    let mut rest = Everything(|path, kind| {
        made_again(path, kind) || unfinished(path.rsplit('/').next().unwrap_or(path))
    });
    Copier::new(cancel, &mut rest).folder(source, target)
}

/// `name`, or the first of `name 2`, `name 3`, ... that nothing uses.
pub(crate) fn free_name(name: &str, occupied: &[String]) -> String {
    let numbered = (2_u64..).map(|number| format!("{name} {number}"));
    std::iter::once(name.to_owned())
        .chain(numbered)
        .find(|name| !occupied.contains(name))
        .expect("finitely many names are occupied")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::create::tests::{create, fixture, payload_path};
    use std::collections::BTreeMap;

    fn tree_bytes(root: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
        fn collect(
            root: &Path,
            directory: &Path,
            files: &mut BTreeMap<std::path::PathBuf, Vec<u8>>,
        ) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    collect(root, &entry.path(), files);
                } else {
                    files.insert(
                        entry.path().strip_prefix(root).unwrap().to_owned(),
                        std::fs::read(entry.path()).unwrap(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        collect(root, root, &mut files);
        files
    }

    #[tokio::test]
    async fn accepted_duplicate_cancellation_preserves_source_and_releases_admission() {
        let (_root, service) = fixture();
        let source = create(&service, "Source").await;
        let source_path = payload_path(&service, &source.id);
        std::fs::write(source_path.join("mods/mod.jar"), b"mod").unwrap();
        let before = tree_bytes(&source_path);
        let task = service.duplicate(&source.id).unwrap();
        task.cancel();
        assert!(matches!(
            task.join().await.unwrap(),
            Err(InstanceError::Cancelled)
        ));
        assert_eq!(service.registry().list().unwrap().len(), 1);
        assert_eq!(tree_bytes(&source_path), before);
        service
            .directories
            .admit(&source.id)
            .unwrap()
            .validate_current()
            .unwrap();
    }

    #[test]
    fn a_free_name_stays_and_a_taken_one_gets_the_first_free_number() {
        let occupied = ["Pack", "Pack copy", "Pack copy 3"].map(String::from);
        for (name, free) in [("Pack copy", "Pack copy 2"), ("pack", "pack")] {
            assert_eq!(free_name(name, &occupied), free);
        }
    }
}
