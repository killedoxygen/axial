//! Matching files to published projects by their bytes. Only an exact hash
//! match makes a file managed content.

use super::{
    catalog::ContentService,
    install::{MutationError, Proof},
    model::{CanonicalId, ContentKind, FileRef, ProjectMetadata, VersionIdentity},
    packs::PackError,
    provenance::{ContentManifest, ManifestEntry},
    provider::MAX_PROVIDER_BATCH_ITEMS,
};
use crate::tasks::CancellationToken;
use std::collections::{BTreeSet, HashMap, HashSet};

/// What a provider published, by its hash.
pub(crate) async fn identities(
    service: &ContentService,
    hashes: impl Iterator<Item = &str>,
    cancel: &CancellationToken,
) -> Result<HashMap<String, VersionIdentity>, MutationError> {
    let service = service.with_cancellation(cancel.clone());
    let hashes = hashes.collect::<BTreeSet<_>>();
    let hashes = hashes.into_iter().map(str::to_owned).collect::<Vec<_>>();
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
async fn projects(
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
    pub(super) proof: Proof,
}

impl LocalFile {
    pub(crate) fn sha512(&self) -> &str {
        &self.proof.sha512
    }

    pub(crate) fn read(
        kind: ContentKind,
        filename: String,
        enabled: bool,
        file: &axial_fs::SourceFile,
    ) -> Result<Self, MutationError> {
        Ok(Self {
            kind,
            filename,
            enabled,
            proof: Proof::read(|limit| file.reader(limit))?,
        })
    }
}

/// Records every file that a provider published. When two files belong to one
/// project, the one the game loads is recorded; the other stays a local file.
pub(crate) async fn recognise(
    service: &ContentService,
    mut files: Vec<LocalFile>,
    identities: &HashMap<String, VersionIdentity>,
    cancel: &CancellationToken,
) -> Result<ContentManifest, MutationError> {
    files.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.filename.cmp(&b.filename))
    });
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
        let Some(identity) = identities.get(&file.proof.sha512) else {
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
                sha512: Some(file.proof.sha512),
                size: Some(file.proof.size),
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
