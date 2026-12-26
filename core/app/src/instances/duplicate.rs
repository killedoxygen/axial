//! A duplicate becomes visible only after its independent payload is published.
//!
//! Display names are metadata, never directory authority. The source remains
//! unchanged.

use std::{collections::HashSet, path::Path};

use super::{
    copy::{Copier, Everything, made_again, unfinished},
    create::{Contents, InstanceService, public_instance},
    directory::InstanceDirectories,
    model::{Instance, InstanceError, InstanceId, InstanceResult},
};
use crate::tasks::{CancellationToken, TaskHandle};
use serde::{Deserialize, Serialize};

impl InstanceService {
    pub fn duplicate(
        &self,
        id: &InstanceId,
        request: DuplicateRequest,
    ) -> InstanceResult<TaskHandle<InstanceResult<Instance>>> {
        let (pin, source_lease) = self.reserve(id)?;
        if crate::content::install::has_pending(self.registry().storage(), id)?
            || super::setup::has_pending(self.registry().storage(), id)?
        {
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
        instance.id = InstanceId::new();
        instance.name = choose_duplicate_name(&instance.name, &names, request.name.as_deref())
            .map_err(|_| InstanceError::NameConflict)?;
        let (_, lease) = self.reserve(&instance.id)?;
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

/// Retained API input: omitting the body or a blank name chooses a suffix.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateRequest {
    pub name: Option<String>,
}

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
        assert_eq!(tree_bytes(&source_path), before);
        service
            .directories
            .admit(&source.id)
            .unwrap()
            .validate_current()
            .unwrap();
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
