//! A duplicate becomes visible only after its independent payload is published.
//!
//! Display names are metadata, never directory authority. The source remains
//! unchanged, and missing optional source files stay missing in the copy.

use std::collections::HashSet;

use super::{
    copy::{Copier, CopyBudget, check_cancel},
    create::{Contents, InstanceService},
    directory::{InstanceDirectories, RegisteredInstance},
    model::{Instance, InstanceError, InstanceId, InstanceResult},
};
use crate::{
    files::{PortableName, ScopedDirectory},
    tasks::{CancellationToken, TaskHandle},
};
use serde::{Deserialize, Serialize};

impl InstanceService {
    pub fn duplicate(
        &self,
        id: &InstanceId,
        request: DuplicateRequest,
    ) -> InstanceResult<TaskHandle<InstanceResult<Instance>>> {
        let pin = self
            .directories
            .library()
            .admit()
            .map_err(|_| InstanceError::LibraryUnavailable)?;
        let new_id = InstanceId::new();
        let source_lease = self
            .directories
            .exclusions()
            .try_acquire([id.as_str()], [])
            .map_err(|_| InstanceError::Busy)?;
        let lease = self
            .directories
            .exclusions()
            .try_acquire([new_id.as_str()], [])
            .map_err(|_| InstanceError::Busy)?;
        if crate::content::install::has_pending(self.registry().storage(), id)? {
            return Err(InstanceError::Busy);
        }
        if super::setup::has_pending(self.registry().storage(), id)? {
            return Err(InstanceError::Busy);
        }
        let source = InstanceDirectories::admit_record(
            self.registry().clone(),
            self.registry().get_live(id)?,
            pin.clone(),
            source_lease,
        )?;
        let names = self
            .registry()
            .list()?
            .into_iter()
            .chain(self.registry().pending()?)
            .map(|record| record.instance.name)
            .collect::<Vec<_>>();
        let mut instance = source.record().instance.clone();
        instance.id = new_id;
        instance.name = choose_duplicate_name(&instance.name, &names, request.name.as_deref())
            .map_err(|_| InstanceError::NameConflict)?;
        let service = self.for_operation(instance.id.clone());
        self.tasks
            .try_spawn(
                (pin.clone(), lease.clone(), source.clone()),
                move |cancel| async move {
                    tokio::task::spawn_blocking(move || {
                        let contents = Contents::Duplicate(source);
                        service.publish_instance(instance, pin, lease, contents, None, cancel)
                    })
                    .await
                    .unwrap_or_else(|error| {
                        if error.is_panic() {
                            std::panic::resume_unwind(error.into_panic());
                        }
                        Err(InstanceError::Cancelled)
                    })
                },
            )
            .map_err(|_| InstanceError::Closed)
    }
}

/// The retained duplicate contract copies user content, with independent bytes.
/// Symbolic links, device entries, portable aliases and oversized trees fail.
pub(crate) fn copy_payload(
    service: &InstanceService,
    source: &RegisteredInstance,
    destination: &ScopedDirectory,
    cancel: &CancellationToken,
) -> InstanceResult<()> {
    let mut copier = Copier {
        service,
        cancel,
        budget: CopyBudget {
            entries: 100_000,
            bytes: 128 * 1024 * 1024 * 1024,
            file_bytes: 4 * 1024 * 1024 * 1024,
        },
        sync: axial_fs::SyncMode::Full,
        leave_out: None,
        copied: None,
        room: None,
    };
    for name in COPIED_DIRECTORIES {
        check_cancel(cancel)?;
        let name = PortableName::new_exact(name).expect("fixed portable name");
        let target = service.fresh_directory(destination, &name)?;
        match source.directory().open_directory(&name) {
            Ok(directory) => copier.tree(directory.capability(), &target)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(InstanceError::DirectoryUnavailable),
        }
    }
    for name in COPIED_FILES {
        let name = PortableName::new_exact(name).expect("fixed portable name");
        copier.file(source.directory().capability(), destination, &name, true)?;
    }
    for name in EMPTY_DIRECTORIES {
        service.fresh_directory(
            destination,
            &PortableName::new_exact(name).expect("fixed portable name"),
        )?;
    }
    Ok(())
}

/// Retained API input: omitting the body or a blank name chooses a suffix.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateRequest {
    pub name: Option<String>,
}

pub(crate) const COPIED_DIRECTORIES: [&str; 5] =
    ["mods", "saves", "resourcepacks", "shaderpacks", "config"];
pub(crate) const COPIED_FILES: [&str; 2] = ["options.txt", "servers.dat"];
pub(crate) const EMPTY_DIRECTORIES: [&str; 2] = ["screenshots", "logs"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DuplicateNameError {
    Conflict,
}

/// The registry calls this inside the reservation transaction, including every
/// pending name in `occupied`. A read-before-reserve check is insufficient.
pub(crate) fn choose_duplicate_name(
    source_name: &str,
    occupied: &[String],
    requested: Option<&str>,
) -> Result<String, DuplicateNameError> {
    let occupied: HashSet<&str> = occupied.iter().map(String::as_str).collect();
    if let Some(name) = requested.map(str::trim).filter(|name| !name.is_empty()) {
        return if occupied.contains(name) {
            Err(DuplicateNameError::Conflict)
        } else {
            Ok(name.to_owned())
        };
    }
    Ok(numbered(&format!("{source_name} copy"), &occupied))
}

/// `name`, or the first of `name 2`, `name 3`, ... that nothing uses.
pub(crate) fn free_name(name: &str, occupied: &[String]) -> String {
    numbered(name, &occupied.iter().map(String::as_str).collect())
}

fn numbered(base: &str, occupied: &HashSet<&str>) -> String {
    if !occupied.contains(base) {
        return base.to_owned();
    }
    (2_u64..)
        .map(|index| format!("{base} {index}"))
        .find(|name| !occupied.contains(name.as_str()))
        .expect("finitely many names are occupied")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instances::create::tests::{create, fixture, payload_path},
        storage::rusqlite::params,
        testing::Fixture,
    };
    use std::{collections::BTreeMap, path::Path};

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

    fn interrupted(service: &InstanceService, source: &InstanceId, phase: &str) -> InstanceId {
        let source = service.directories.admit(source).unwrap();
        let pin = service.directories.library().admit().unwrap();
        let id = InstanceId::new();
        let stage_name = format!("stage-{id}");
        let record = service.registry().storage().transaction(|tx| -> InstanceResult<_> {
            let record = service.registry().reserve_duplicate(
                tx,
                source.record(),
                id.clone(),
                None,
                &pin.library_id().to_string(),
            )?;
            tx.execute(
                "INSERT INTO instance_creations(instance_id,record_json,stage_name,phase) VALUES(?1,?2,?3,'building')",
                params![id.as_str(), serde_json::to_string(&record).unwrap(), stage_name],
            )?;
            Ok(record)
        }).unwrap();
        let parent = service.ensure_parent(&pin).unwrap();
        let stage = service
            .fresh_directory(&parent, &PortableName::new_exact(&stage_name).unwrap())
            .unwrap();
        copy_payload(service, &source, &stage, &CancellationToken::new()).unwrap();
        service
            .registry()
            .storage()
            .transaction(|tx| -> InstanceResult<()> {
                tx.execute(
                    "UPDATE instance_creations SET phase=?2 WHERE instance_id=?1",
                    params![id.as_str(), phase],
                )?;
                Ok(())
            })
            .unwrap();
        if phase == "published" {
            let (outcome, _) = stage
                .move_no_replace(
                    &parent,
                    &PortableName::new_exact(&record.directory_name).unwrap(),
                )
                .into_parts();
            assert!(matches!(
                outcome,
                axial_fs::DirectoryMoveOutcome::Applied(_)
            ));
        }
        id
    }

    #[tokio::test]
    async fn accepted_duplicate_cancellation_preserves_source_and_releases_admission() {
        let (_root, service) = fixture();
        let source = create(&service, "Source").await;
        let source_path = payload_path(&service, &source.id);
        std::fs::write(source_path.join("mods/mod.jar"), b"mod").unwrap();
        let before = tree_bytes(&source_path);
        let task = service
            .duplicate(&source.id, DuplicateRequest::default())
            .unwrap();
        assert!(task.cancel());
        assert!(matches!(
            task.join().await.unwrap(),
            Err(InstanceError::Cancelled)
        ));
        assert_eq!(service.registry().list().unwrap().len(), 1);
        assert!(service.registry().pending().unwrap().is_empty());
        assert!(service.pending().unwrap().is_empty());
        assert!(!service.has_unsettled_effects());
        assert_eq!(tree_bytes(&source_path), before);
        service
            .directories
            .admit(&source.id)
            .unwrap()
            .validate_current()
            .unwrap();
    }

    #[tokio::test]
    async fn duplicate_restart_cancels_building_and_finishes_publication() {
        for phase in ["building", "ready", "published"] {
            let fixture = Fixture::new();
            let service = fixture.instances();
            let source = create(&service, "Source").await;
            let source_path = payload_path(&service, &source.id);
            std::fs::write(source_path.join("mods/mod.jar"), b"mod").unwrap();
            let before = tree_bytes(&source_path);
            let id = interrupted(&service, &source.id, phase);
            assert_eq!(service.registry().list().unwrap().len(), 1);
            drop(service);

            let fixture = Fixture::builder().reopen(fixture);
            let service = fixture.instances();
            let recovered = service
                .recover_creation(&id)
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap();
            if phase == "building" {
                assert!(recovered.is_none());
                assert!(
                    !source_path
                        .parent()
                        .unwrap()
                        .join(format!("stage-{id}"))
                        .exists()
                );
                assert!(!payload_path(&service, &id).exists());
                assert_eq!(service.registry().list().unwrap().len(), 1);
            } else {
                assert_eq!(recovered.unwrap().id, id);
                assert_eq!(tree_bytes(&payload_path(&service, &id)), before);
                assert_eq!(service.registry().list().unwrap().len(), 2);
            }
            assert_eq!(tree_bytes(&source_path), before);
            assert!(service.pending().unwrap().is_empty());
            assert!(!service.has_unsettled_effects());
        }
    }

    #[test]
    fn names_fill_copy_suffix_holes_and_refuse_explicit_conflicts() {
        let occupied = vec!["Pack".into(), "Pack copy".into(), "Pack copy 3".into()];
        for (source, requested, expected) in [
            ("Pack", None, Ok("Pack copy 2")),
            ("Pack", Some(" \t "), Ok("Pack copy 2")),
            ("Other", None, Ok("Other copy")),
            (
                "Pack",
                Some(" Pack copy "),
                Err(DuplicateNameError::Conflict),
            ),
            ("Pack", Some(" My copy \n"), Ok("My copy")),
            ("Pack", Some("pack"), Ok("pack")),
        ] {
            assert_eq!(
                choose_duplicate_name(source, &occupied, requested),
                expected.map(String::from),
                "{source} {requested:?}"
            );
        }
    }

    #[test]
    fn missing_name_uses_defaults_and_input_cannot_supply_destination_authority() {
        assert_eq!(
            serde_json::from_str::<DuplicateRequest>("{}").unwrap(),
            DuplicateRequest::default()
        );
        assert!(
            serde_json::from_str::<DuplicateRequest>(r#"{"name":"Copy","path":"/elsewhere"}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<DuplicateRequest>(r#"{"name":42}"#).is_err());
    }
}
