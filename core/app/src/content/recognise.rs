//! Matching files to published projects by their bytes. Only an exact hash
//! match makes a file managed content.

use super::{
    catalog::ContentService,
    install::{MAX_CONTENT_FILE_BYTES, MutationError, Proof},
    model::{CanonicalId, ContentKind, FileRef, ProjectMetadata, VersionIdentity},
    packs::PackError,
    provenance::{ContentManifest, ManifestEntry},
    provider::MAX_PROVIDER_BATCH_ITEMS,
};
use crate::tasks::CancellationToken;
use std::collections::{HashMap, HashSet};

pub(super) async fn identities(
    service: &ContentService,
    hashes: &[String],
    cancel: &CancellationToken,
) -> Result<HashMap<String, VersionIdentity>, MutationError> {
    let service = service.with_cancellation(cancel.clone());
    let mut identities = HashMap::new();
    for hashes in hashes.chunks(MAX_PROVIDER_BATCH_ITEMS) {
        identities.extend(service.identify(hashes).await.map_err(|_| {
            if cancel.is_cancelled() {
                MutationError::Cancelled
            } else {
                MutationError::Pack(PackError::Provider)
            }
        })?);
    }
    Ok(identities)
}

/// Best-effort display metadata: a provider failure leaves projects out.
pub(super) async fn projects(
    service: &ContentService,
    ids: impl IntoIterator<Item = CanonicalId>,
    cancel: &CancellationToken,
) -> HashMap<CanonicalId, ProjectMetadata> {
    let service = service.with_cancellation(cancel.clone());
    let mut ids = ids.into_iter().collect::<Vec<_>>();
    ids.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let mut projects = HashMap::new();
    for ids in ids.chunks(MAX_PROVIDER_BATCH_ITEMS) {
        projects.extend(service.metadata(ids).await.unwrap_or_default());
    }
    projects
}

/// A file in one of an instance's content folders, not yet matched.
pub(crate) struct LocalFile {
    pub kind: ContentKind,
    /// The name without `.disabled`.
    pub filename: String,
    pub enabled: bool,
    sha512: String,
    size: u64,
}

impl LocalFile {
    pub(crate) fn read(
        kind: ContentKind,
        filename: String,
        enabled: bool,
        file: &axial_fs::SourceFile,
    ) -> Result<Self, MutationError> {
        let size = file.revision().map_err(|_| MutationError::Files)?.size();
        if size > MAX_CONTENT_FILE_BYTES {
            return Err(MutationError::Capacity);
        }
        let Proof { size, sha512 } = Proof::read(|limit| file.reader(limit))?;
        Ok(Self {
            kind,
            filename,
            enabled,
            sha512,
            size,
        })
    }
}

/// Records every file that a provider published. When two files belong to one
/// project, the one the game loads is recorded; the other stays a local file.
pub(crate) async fn recognise(
    service: &ContentService,
    mut files: Vec<LocalFile>,
    cancel: &CancellationToken,
) -> Result<ContentManifest, MutationError> {
    files.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.filename.cmp(&b.filename))
    });
    let hashes = files
        .iter()
        .map(|file| file.sha512.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if hashes.is_empty() {
        return Ok(ContentManifest::default());
    }
    let identities = identities(service, &hashes, cancel).await?;
    let id = |identity: &VersionIdentity| {
        CanonicalId::for_project(identity.provider, &identity.project_id)
    };
    let projects = projects(
        service,
        identities.values().map(id).collect::<HashSet<_>>(),
        cancel,
    )
    .await;
    if cancel.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    let mut entries = Vec::new();
    let mut known = HashSet::new();
    let mut disabled = Vec::new();
    for file in files {
        let Some(identity) = identities.get(&file.sha512) else {
            continue;
        };
        let id = id(identity);
        let project = projects.get(&id);
        if known.contains(&id) || project.is_some_and(|project| project.kind != file.kind) {
            continue;
        }
        let entry = ManifestEntry::managed(
            id.clone(),
            identity.provider,
            identity.project_id.clone(),
            identity.version_id.clone(),
            file.kind,
            &FileRef {
                url: String::new(),
                filename: file.filename,
                sha1: None,
                sha512: Some(file.sha512),
                size: Some(file.size),
                primary: true,
            },
            identity.dependencies.clone(),
            project
                .map(|project| project.title.clone())
                .or_else(|| identity.title.clone()),
        );
        // A name that content ownership cannot hold leaves the file local.
        let Ok(entry) = entry else { continue };
        if !file.enabled {
            disabled.push(id.clone());
        }
        known.insert(id);
        entries.push(entry);
    }
    let mut manifest = ContentManifest::default();
    manifest.try_upsert_batch(entries)?;
    for id in disabled {
        manifest.try_set_enabled(&id, false)?;
    }
    Ok(manifest)
}
